# Getting Started

This guide walks you through prerequisites, two complete 5-minute starter projects (a 2D game and a desktop application), and running the built-in `Horizon.Testing` example suite.

## Prerequisites

- **.NET 11 SDK** (pinned in `global.json`)
- A GPU with **Vulkan 1.3+** support (on macOS and iOS, Horizon runs over MoltenVK automatically)

---

## Starter 1: Your First 2D Game

This starter creates a lit 2D arena with a controllable glowing player, collectible targets, and a UIX HUD. The full compiling project lives in [`samples/HelloGame`](../samples/HelloGame).

### 1. Create the Project

```powershell
dotnet new console -n HelloGame
cd HelloGame
```

Update `HelloGame.csproj`:

```xml
<Project Sdk="Microsoft.NET.Sdk">

  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>net11.0</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings>
    <Nullable>enable</Nullable>
  </PropertyGroup>

  <ItemGroup>
    <PackageReference Include="bogzxo.Horizon.Engine" Version="2.1.0" />
    <PackageReference Include="bogzxo.Horizon.Platform.Desktop" Version="2.1.0" />
    <PackageReference Include="bogzxo.Horizon.UI" Version="2.1.0" />
  </ItemGroup>

</Project>
```

> **Note:** `Scene2D` lives in `Horizon.UI` (namespace `Horizon.Engine`), because it pre-wires a `UICompositor` alongside the 2D renderer and camera. Always include `bogzxo.Horizon.UI` when using `Scene2D`.

### 2. Entry Point (`Program.cs`)

```csharp
using Horizon.Core;
using Horizon.Engine;

using HelloGame;

// Horizon loads shaders, fonts, and skins relative to the executable directory.
// `dotnet run` defaults to the project directory, so switch first.
Directory.SetCurrentDirectory(AppContext.BaseDirectory);

// Register the desktop platform (window, input, audio) before creating GameEngine.
Horizon.Platform.Desktop.DesktopPlatform.Install();

using var engine = new GameEngine(WindowManagerConfiguration.Default1600x900 with
{
    WindowTitle = "Hello Horizon"
});

engine.Run<MainScene>();
```

### 3. Scene (`MainScene.cs`)

```csharp
using System.Numerics;

using Horizon.Engine;
using Horizon.Input;
using Horizon.Rendering;
using Horizon.Rendering.Lighting;
using Horizon.UI.Components;

namespace HelloGame;

public sealed class MainScene : Scene2D
{
    private static readonly Vector3 WallColor = new(0.45f, 0.48f, 0.56f);
    private static readonly Vector3 PlayerColor = new(0.35f, 0.85f, 1.0f);
    private static readonly Vector3 TargetColor = new(1.0f, 0.78f, 0.25f);

    private const float PlayerSpeed = 340.0f;
    private const float PlayerRadius = 18.0f;
    private const float TargetRadius = 14.0f;
    private const float ArenaHalfWidth = 360.0f;
    private const float ArenaHalfHeight = 220.0f;

    private readonly Random random = new();
    private readonly Label scoreLabel;

    private Vector2 playerPosition;
    private Vector2 targetPosition = new(180.0f, 90.0f);
    private Light2D? playerLight;
    private Light2D? targetLight;
    private int score;

    public MainScene()
        : base(lit: true, fancy: true)
    {
        // UI components do not touch the GPU, so they can be created in the constructor.
        var hud = UI.CreateModule();

        scoreLabel = hud.AddComponent(new Label("Score: 0  |  Move: WASD / Arrows  |  F: Toggle lighting")
        {
            Anchor = Origin.TopLeft,
            Position = new Vector2(24.0f, -24.0f),
            TextScale = 0.35f
        });

        hud.AddComponent(new Button("Reset")
        {
            Anchor = Origin.TopRight,
            Position = new Vector2(-24.0f, -24.0f),
            OnPressed = ResetGame
        });
    }

    public override void Initialize()
    {
        // Always call base.Initialize() first. GPU resources (lights, textures,
        // shaders) are created here on the render thread—never in the constructor.
        base.Initialize();

        Lighting!.Ambient = new Vector3(0.14f, 0.16f, 0.22f);

        playerLight = Lighting.AddLight(new Light2D
        {
            Radius = 360.0f,
            Intensity = 1.4f,
            Size = 12.0f,
            Color = PlayerColor
        });

        targetLight = Lighting.AddLight(new Light2D
        {
            Position = targetPosition,
            Radius = 220.0f,
            Intensity = 1.2f,
            Size = 10.0f,
            Color = TargetColor
        });

        Shapes.Describe = shapes =>
        {
            shapes.FillRectangle(new Vector2(-ArenaHalfWidth - 16, -ArenaHalfHeight - 16), new Vector2(ArenaHalfWidth + 16, -ArenaHalfHeight), WallColor);
            shapes.FillRectangle(new Vector2(-ArenaHalfWidth - 16, ArenaHalfHeight), new Vector2(ArenaHalfWidth + 16, ArenaHalfHeight + 16), WallColor);
            shapes.FillRectangle(new Vector2(-ArenaHalfWidth - 16, -ArenaHalfHeight), new Vector2(-ArenaHalfWidth, ArenaHalfHeight), WallColor);
            shapes.FillRectangle(new Vector2(ArenaHalfWidth, -ArenaHalfHeight), new Vector2(ArenaHalfWidth + 16, ArenaHalfHeight), WallColor);

            shapes.FillCircle(targetPosition, TargetRadius, TargetColor);
            shapes.FillCircle(playerPosition, PlayerRadius, PlayerColor);
        };
    }

    public override void UpdateState(float dt)
    {
        Vector2 viewport = Engine.WindowManager.ViewportSize;
        if (viewport != camera.ViewSize && viewport.X > 0.0f && viewport.Y > 0.0f)
            camera.ViewSize = viewport;

        base.UpdateState(dt);

        var keyboard = Engine.Input.Keyboard;
        var move = new Vector2(
            keyboard.Axis(Key.A, Key.D) + keyboard.Axis(Key.Left, Key.Right),
            keyboard.Axis(Key.S, Key.W) + keyboard.Axis(Key.Down, Key.Up));

        if (move.LengthSquared() > 1.0f)
            move = Vector2.Normalize(move);

        playerPosition += move * (PlayerSpeed * dt);
        playerPosition = new Vector2(
            Math.Clamp(playerPosition.X, -ArenaHalfWidth + PlayerRadius, ArenaHalfWidth - PlayerRadius),
            Math.Clamp(playerPosition.Y, -ArenaHalfHeight + PlayerRadius, ArenaHalfHeight - PlayerRadius));

        if (Vector2.Distance(playerPosition, targetPosition) <= PlayerRadius + TargetRadius)
        {
            score++;
            SpawnTarget();
            UpdateScoreLabel();
        }

        if (keyboard.WasPressed(Key.F))
        {
            Fancy = !Fancy;
            UpdateScoreLabel();
        }

        if (playerLight is not null) playerLight.Position = playerPosition;
        if (targetLight is not null) targetLight.Position = targetPosition;
    }

    private void SpawnTarget()
    {
        targetPosition = new Vector2(
            random.NextSingle() * (ArenaHalfWidth * 1.6f) - ArenaHalfWidth * 0.8f,
            random.NextSingle() * (ArenaHalfHeight * 1.6f) - ArenaHalfHeight * 0.8f);
    }

    private void ResetGame()
    {
        score = 0;
        playerPosition = Vector2.Zero;
        SpawnTarget();
        UpdateScoreLabel();
    }

    private void UpdateScoreLabel()
    {
        string mode = Fancy ? "Path-Traced" : "Direct";
        scoreLabel.Text = $"Score: {score}  |  Lighting: {mode} (F)  |  Move: WASD / Arrows";
    }
}
```

Run it with `dotnet run`.

---

## Starter 2: Your First Desktop App (`Horizon.UI`)

This starter builds a low-idle-CPU desktop task app with custom window chrome, a menu bar, a `.hor` HIDL layout, and safe background-thread updates. The full compiling project lives in [`samples/HelloDesktopApp`](../samples/HelloDesktopApp).

### 1. Project File (`HelloDesktopApp.csproj`)

Use the same three NuGet packages as Starter 1, and copy `Assets/**` to the output directory:

```xml
<ItemGroup>
  <None Update="Assets\**\*.*">
    <CopyToOutputDirectory>PreserveNewest</CopyToOutputDirectory>
  </None>
</ItemGroup>
```

### 2. Entry Point (`Program.cs`)

```csharp
using Horizon.Core;
using Horizon.Engine;

using HelloDesktopApp;

Directory.SetCurrentDirectory(AppContext.BaseDirectory);
Horizon.Platform.Desktop.DesktopPlatform.Install();

var config = new GameEngineConfiguration
{
    Gamepads = false,
    WindowConfiguration = WindowManagerConfiguration.Default1600x900 with
    {
        WindowTitle = "Hello Horizon.UI",
        WindowSize = new(960, 640),
        Mode = RunMode.Application,
        CustomFrame = true,
        ScaleToDisplay = true
    }
};

using var engine = new GameEngine(config);
engine.Run<NotesScene>();
```

### 3. Layout (`Assets/layout.hor`)

```js
#define layout

let title = compositor.title_bar({
    title: "Hello Horizon.UI",
    icon: "notebook",
    anchor: "top",
    fill: "horizontal"
});

let menu = compositor.menu_bar({ parent: title });

let body = compositor.stack({
    anchor: "center",
    fill: "both",
    padding: vec(20, 56, 20, 44),
    spacing: 12,
    stretch: true
});

let heading = compositor.label({ parent: body, text: "Tasks", text_scale: 0.45 });

let input_row = compositor.stack({ parent: body, direction: "horizontal", spacing: 8 });
let input = compositor.textbox({ parent: input_row, placeholder: "Type a task and press Enter...", size: vec(420, 0) });
let add_btn = compositor.button({ parent: input_row, label: "Add" });
let sync_btn = compositor.button({ parent: input_row, label: "Run background job" });

let tasks = compositor.list({
    parent: body,
    rows: 12,
    fill: "both",
    items: [
        "Try typing a new task above",
        "Click 'Run background job' to see safe off-thread updates",
        "Use File -> Clear to empty the list"
    ]
});

let status = compositor.status_bar({ anchor: "bottom", fill: "horizontal" });
```

### 4. Scene (`NotesScene.cs`)

```csharp
using System.Collections.Concurrent;
using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Skinning;

namespace HelloDesktopApp;

public sealed class NotesScene : Scene
{
    public override Camera ActiveCamera { get; protected set; }

    private readonly Camera2D camera;
    private readonly UICompositor compositor;
    private readonly TextBox input;
    private readonly ListBox tasks;
    private readonly StatusItem countItem;
    private readonly StatusItem stateItem;

    private readonly List<string> items = [];
    private readonly ConcurrentQueue<string> completedJobs = new();
    private int jobCounter;

    public NotesScene()
    {
        UISkins.Use("flat");

        camera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        ActiveCamera = camera;

        compositor = AddComponent(new UICompositor(camera));
        compositor.ResizesWindow = true;

        var layout = compositor.CreateModule().LoadLayout("Assets/layout.hor");

        input = layout.Get<TextBox>("input");
        tasks = layout.Get<ListBox>("tasks");
        items.AddRange(tasks.Items);

        layout.Get<Button>("add_btn").OnPressed = AddCurrentInput;
        layout.Get<Button>("sync_btn").OnPressed = StartBackgroundJob;
        input.OnSubmitted = _ => AddCurrentInput();

        var fileMenu = layout.Get<MenuBar>("menu").AddMenu("File");
        fileMenu.Add("Clear tasks", ClearTasks, "Ctrl+Shift+Delete")
            .IsEnabled = () => items.Count > 0;
        fileMenu.AddSeparator();
        fileMenu.Add("Quit", () => Engine.WindowManager.Close(), "Alt+F4");

        var statusBar = layout.Get<StatusBar>("status");
        stateItem = statusBar.Add("Ready");
        countItem = statusBar.Add($"{items.Count} tasks", right: true);
    }

    public override void PostInit()
    {
        base.PostInit();
        Engine.Graphics.ClearColor = new Vector4(0.11f, 0.12f, 0.15f, 1.0f);
    }

    public override void UpdateState(float dt)
    {
        Vector2 viewport = Engine.WindowManager.ViewportSize;
        if (viewport != camera.ViewSize && viewport.X > 0.0f && viewport.Y > 0.0f)
            camera.ViewSize = viewport;

        base.UpdateState(dt);

        bool changed = false;
        while (completedJobs.TryDequeue(out string? result))
        {
            items.Add(result);
            changed = true;
        }

        if (changed)
        {
            RefreshList();
            stateItem.Text = "Background job completed";
        }
    }

    private void AddCurrentInput()
    {
        string text = input.Text.Trim();
        if (text.Length == 0) return;

        items.Add(text);
        input.Text = string.Empty;
        RefreshList();
        stateItem.Text = "Task added";
    }

    private void ClearTasks()
    {
        items.Clear();
        RefreshList();
        stateItem.Text = "Cleared";
    }

    private void StartBackgroundJob()
    {
        int id = Interlocked.Increment(ref jobCounter);
        stateItem.Text = $"Running job #{id}...";

        _ = Task.Run(async () =>
        {
            await Task.Delay(600);
            completedJobs.Enqueue($"Finished background job #{id} at {DateTime.Now:HH:mm:ss}");
            Engine.WindowManager.Wake();
        });
    }

    private void RefreshList()
    {
        tasks.Items = [.. items];
        countItem.Text = items.Count == 1 ? "1 task" : $"{items.Count} tasks";
    }
}
```

---

## Why Those Two Startup Lines Matter

Every desktop Horizon app starts with:

1. `Directory.SetCurrentDirectory(AppContext.BaseDirectory);` — Horizon resolves `shaders/`, `Assets/fonts/`, and `Assets/uix/` relative to the current working directory. `dotnet run` launches from the project folder rather than `bin/Debug/net11.0/`, so setting the directory ensures assets are found.
2. `Horizon.Platform.Desktop.DesktopPlatform.Install();` — Registers the desktop host (windowing, input, audio). Calling `new GameEngine(...)` without installing a platform throws immediately.

---

## Running the Built-In Examples (`Horizon.Testing`)

If you have cloned the Horizon repository, `Horizon.Testing` is the fastest way to explore every engine and UI feature:

```powershell
cd Horizon.Testing
dotnet run                  # Opens the interactive selector
dotnet run -- lighting      # Jump straight into an example by id or alias
dotnet run -- --checks      # Run all 14 automated self-checks and exit with failure count
```

### Global Hotkeys in `Horizon.Testing`

| Key / Control | Action |
|---|---|
| `Esc` | Return to the example selector |
| `Page Up` / `Page Down` | Previous / next example |
| `F1` | Toggle the on-screen controls card |
| `F3` | Cycle `PerformanceOverlay` (pill, full card, hidden) |
| `F4` / `F5` | Cycle render scale (`Auto`, `Native`, `75%`, `50%`) / open render scale picker |
| `F6` / `F7` | Cycle UI skin / cycle theme within current skin |
| `F8` / `F9` | Pause simulation / step one tick while paused |
| `F10` | Toggle the `SkylineDebugger` (Debug builds only) |
| `F11` | Toggle VSync |
| Gamepad `Back` + `LB`/`RB` | Return to selector (`Back` tap) or switch examples (`Back` + bumper) |

## Next Steps

Read **[Core Concepts](core-concepts.md)** next—understanding Horizon's 3-thread model and coordinate system up front will save you hours of debugging.
