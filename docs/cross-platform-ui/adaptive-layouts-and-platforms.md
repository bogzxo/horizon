# Adaptive Layouts, HiDPI & Multi-Platform Deployment

This guide shows how to structure a single shared `net11.0` UI library using `Horizon.UI` and `flat` themes so it runs cleanly across **Windows, macOS, Linux, Android, and iOS**.

---

## 1. Scaling Across Desktop & Mobile Displays

| Target | Recommended Configuration |
|---|---|
| **Desktop (Windows / macOS / Linux)** | Set `ScaleToDisplay = true` in `WindowManagerConfiguration` (automatic OS HiDPI scaling). Optionally let users zoom the UI with `compositor.Scale` (`0.75f`–`2.0f`). Leave `UIModule.DesignSize` unset so windows reflow to their real size. |
| **Mobile & Tablets (Android / iOS)** | `UICompositor.MinimumShortEdge = 720f` automatically caps `DisplayScale` on small high-DPI phone screens so controls stay readable and tappable without overflowing the viewport. |

---

## 2. Capability Gating Across Platform Heads

Follow the `HexHost` pattern from `Hex` (`Hex.Core/HexHost.cs`): keep all scenes and UI in a shared `net11.0` library (`MyApp.Core`), and pass a small capability descriptor from each thin platform head (`MyApp.Desktop`, `MyApp.Android`, `MyApp.iOS`):

```csharp
public sealed record AppCapabilities(
    bool CustomWindowChrome,   // true on Desktop (TitleBar + ResizesWindow), false on Mobile
    bool NativeFileDialogs,    // true on macOS (PlatformDialogs.IsSupported), false elsewhere -> UIFileBrowser
    bool CompactTouchTargets); // true on Phones/Tablets -> taller rows & collapsible sidebar
```

- **Desktop head (`Program.cs`):** `DesktopPlatform.Install()`, `RunMode.Application`, `CustomFrame = true`, `ScaleToDisplay = true`, `Gamepads = false`.
- **Android head (`HorizonActivity`):** Subclass `Horizon.Platform.Android.HorizonActivity`, remove conflicting `Android.Widget`/`Android.Views` implicit usings, bundle precompiled `.hzshaders` packs (see [Mobile Platforms](../guides/mobile-platforms.md)).
- **iOS head (`HorizonAppDelegate`):** Subclass `Horizon.Platform.iOS.HorizonAppDelegate` with `HorizonSceneDelegate` in `Info.plist`.

---

## 3. Complete Blueprint: Adaptive Cross-Platform Flat UI Scene

This scene runs on Desktop (with a frameless `TitleBar`, `MenuBar`, and persistent sidebar) and automatically adapts to compact/tablet viewports (collapsing the sidebar into a toggleable drawer and enlarging touch targets), while handling mouse, touch, keyboard, and gamepad seamlessly:

```csharp
using System.Collections.Concurrent;
using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Skinning;

namespace MyCrossPlatformApp;

public sealed class AppScene : Scene
{
    public override Camera ActiveCamera { get; protected set; }

    private readonly AppCapabilities caps;
    private readonly Camera2D camera;
    private readonly UICompositor compositor;
    private readonly UIModule module;
    private readonly StackPanel sidebar;
    private readonly StackPanel detail;
    private readonly ListBox list;
    private readonly Label detailBody;
    private readonly ConcurrentQueue<string> incoming = new();

    private Vector2 lastViewport;
    private bool sidebarVisible = true;

    public AppScene(AppCapabilities caps)
    {
        this.caps = caps;

        // Crisp procedural flat theme across all OSes and DPIs
        UISkins.Use("flat", theme: "horizon");

        camera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        ActiveCamera = camera;

        compositor = AddComponent(new UICompositor(camera));
        compositor.ResizesWindow = caps.CustomWindowChrome;

        module = compositor.CreateModule();

        // Desktop-only custom title bar + menu bar
        if (caps.CustomWindowChrome)
        {
            var title = module.AddComponent(new TitleBar
            {
                Title = "My Cross-Platform App",
                Icon = "layers",
                Anchor = Origin.Top,
                Fill = UIFill.Horizontal
            });

            var file = title.Add(new MenuBar()).AddMenu("File");
            file.Add("Refresh", StartRefresh, "Ctrl+R");
            file.AddSeparator();
            file.Add("Quit", () => Engine.WindowManager.Close(), "Alt+F4");
        }

        // Main horizontal split: sidebar + detail pane
        var shell = module.AddComponent(new StackPanel
        {
            Direction = UIDirection.Horizontal,
            Anchor = Origin.Center,
            Fill = UIFill.Both,
            Spacing = 12,
            Padding = caps.CustomWindowChrome ? new UIEdges(16, 48, 16, 16) : new UIEdges(12)
        });

        sidebar = shell.Add(new StackPanel { Spacing = 8, Stretch = true });
        sidebar.Add(new Label("Items") { Bold = true });

        list = sidebar.Add(new ListBox
        {
            Fill = UIFill.Both,
            Rows = 12,
            Items = ["Overview", "Activity", "Settings"]
        });

        // Works with mouse click, touch tap, keyboard arrows, and gamepad UINavigator
        list.OnChanged = item => detailBody.Text = $"Selected: {item}";

        // Works with right-click on desktop AND 0.5s long-press on touchscreens
        list.OnContextMenu = point =>
        {
            var menu = new Menu("Item");
            menu.Add("Refresh", StartRefresh);
            ContextMenu.Show(module, menu, point);
        };

        detail = shell.Add(new StackPanel { Spacing = 12, Stretch = true, Fill = UIFill.Both });
        var toggleSidebar = detail.Add(new Button("Toggle Sidebar")
        {
            Size = new Vector2(0, caps.CompactTouchTargets ? 48 : 34),
            OnPressed = () =>
            {
                sidebarVisible = !sidebarVisible;
                sidebar.Visible = sidebarVisible;
                lastViewport = default; // Trigger responsive reflow
            }
        });

        detailBody = detail.Add(new Label("Select an item or press Ctrl+R / Refresh."));
    }

    public override void PostInit()
    {
        base.PostInit();
        Engine.Graphics.ClearColor = new Vector4(0.05f, 0.08f, 0.13f, 1.0f);
    }

    public override void UpdateState(float dt)
    {
        Vector2 rawViewport = Engine.WindowManager.ViewportSize;
        if (rawViewport != camera.ViewSize && rawViewport.X > 0.0f && rawViewport.Y > 0.0f)
            camera.ViewSize = rawViewport;

        base.UpdateState(dt);

        // Drain off-thread results on the simulation/UI thread
        while (incoming.TryDequeue(out string? msg))
            detailBody.Text = msg;

        // Reflow panes only when logical UI viewport dimensions change
        Vector2 viewport = rawViewport / MathF.Max(0.01f, compositor.UIScale);
        if (viewport != lastViewport)
        {
            lastViewport = viewport;
            bool compact = viewport.X < 760.0f;
            float sidebarWidth = compact ? viewport.X * 0.42f : 260.0f;
            sidebar.Size = new Vector2(sidebarVisible ? sidebarWidth : 0.0f, 0.0f);
        }
    }

    private void StartRefresh()
    {
        detailBody.Text = "Loading...";
        _ = Task.Run(async () =>
        {
            await Task.Delay(300);
            incoming.Enqueue($"Updated at {DateTime.Now:HH:mm:ss}");
            Engine.WindowManager.Wake();
        });
    }
}
```

## Next Steps

- Review desktop-specific chrome, backdrops, and sleep/wake residency in **[Desktop Applications](../ui/desktop-applications.md)**.
- Configure Android/iOS heads and `.hzshaders` packs in **[Mobile Platforms](../guides/mobile-platforms.md)**.
- Customize `flat` palettes and `surface_styles` in **[Authoring Skins & Themes](../ui/authoring-skins-and-themes.md)**.
