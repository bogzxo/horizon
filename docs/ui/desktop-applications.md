# Desktop Applications

Horizon runs native, low-idle-CPU desktop applications with the same Vulkan renderer that powers its games. [Hex](https://github.com/bogzxo/hex)—a code editor, terminal, and agent workspace—is built on this exact path.

![Hex editor drawn by Horizon.UI](../guide/images/hex-editor.webp)

---

## 1. Event-Driven Mode (`RunMode.Application`)

By default (`RunMode.Game`), Horizon renders continuously and ticks at 120 Hz. For desktop tools, switch to `RunMode.Application`:

```csharp
var config = new GameEngineConfiguration
{
    Gamepads = false, // Skip controller driver probing on startup
    WindowConfiguration = WindowManagerConfiguration.Default1600x900 with
    {
        WindowTitle = "My Desktop App",
        Mode = RunMode.Application,           // Enables ApplicationBehaviour.All
        CustomFrame = true,                   // Frameless window for TitleBar
        ScaleToDisplay = true,                // OS HiDPI scaling
        VSync = true
    }
};
```

`RunMode.Application` enables `ApplicationBehaviour.All` (`DrawOnChange | SlowWhenIdle | WaitForEvents`):

- **`DrawOnChange`:** The render thread blocks in `WaitForDemand()` until input arrives or `UIDrawList` diffs detect a visual change. An unchanged tick costs the GPU nothing.
- **`SlowWhenIdle`:** Simulation drops to ~24 Hz (focused) / ~10 Hz (unfocused) during calm animations and down to 0.25 s (2 s minimized) at rest.
- **`WaitForEvents`:** The platform thread blocks on OS events instead of busy-polling.

### Waking the Loop on Demand

Because the app sleeps when idle, timers, animations, and background tasks must tell `WindowManager` when to wake:

| Method | When to call it |
|---|---|
| `Engine.WindowManager.Wake()` | From any thread (e.g., after enqueuing background work) to wake the simulation thread immediately. |
| `Engine.WindowManager.RequestTickIn(seconds)` | Schedule a future wake without spinning a timer (e.g., caret blink, resize debounce, autosave). |
| `Engine.WindowManager.RequestSmooth()` | Request display-paced smooth frames while an active tween/fade is running. |
| `Engine.WindowManager.RequestFrames()` | Request a brief burst of frames from any thread. |

---

## 2. Custom Window Chrome (`CustomFrame`, `TitleBar`, `MenuBar`)

Setting `CustomFrame = true` removes the OS title bar and border so your UI draws its own:

```js
#define layout

let title = compositor.title_bar({
    title: "Notes",
    icon: "notebook",
    anchor: "top",
    fill: "horizontal"
});

let menu = compositor.menu_bar({ parent: title });
```

In C#, enable edge resizing on the compositor so users can drag window borders normally:

```csharp
compositor.ResizesWindow = true;
```

- `TitleBar` supports dragging to move, double-clicking to maximize, minimize/maximize/close buttons, `CenterAccessory` (e.g., a centered search/command trigger), and document proxy icons (`ProxyIcon`, `ProxyPath`, `DocumentModified`).
- Useful `WindowManagerConfiguration` flags for desktop utilities: `Maximized`, `StartHidden` (tray/resident apps), and `WindowIcon`.

![Hex layout designer and settings window](../guide/images/hex-designer.webp)

---

## 3. Background Work & Async Without `Dispatcher.Invoke`

Never mutate `UIComponent`s from `Task.Run`, file watchers, network sockets, or PTY threads. Use one of two clean patterns:

### Pattern A: `ConcurrentQueue<T>` + `WindowManager.Wake()`

Best for streams, file watchers, IPC, or simple background jobs (see [`samples/HelloDesktopApp`](../../samples/HelloDesktopApp)):

```csharp
private readonly ConcurrentQueue<string> results = new();

private void RunSearch(string query)
{
    _ = Task.Run(() =>
    {
        foreach (string match in SearchDisk(query))
            results.Enqueue(match);

        Engine.WindowManager.Wake();
    });
}

public override void UpdateState(float dt)
{
    base.UpdateState(dt);

    bool dirty = false;
    while (results.TryDequeue(out string? match))
    {
        tree.Items.Add(new UITreeItem(match, "search"));
        dirty = true;
    }

    if (dirty)
        tree.Refresh();
}
```

### Pattern B: `WorkScheduler` + `UIWorkCards`

`Horizon.Core.Threading.WorkScheduler` deduplicates background tasks by string key, runs them on the thread pool, invokes `Woken` (`Engine.WindowManager.Wake`), and delivers completion callbacks on the simulation thread when you call `scheduler.Pump()` in `UpdateState`.

### Pattern C: Off-Thread Image Decode → Render-Thread GPU Upload

To load images or SVG/diagram bitmaps without stalling the UI (the pattern `Hex` uses for notebooks):
1. Decode pixels (`ImagePixels`) on a background thread and enqueue them.
2. Call `Engine.WindowManager.RequestExclusive()`.
3. In the `WindowManager.Exclusive` render-thread callback, call `Texture.FromPixels(...)` and push the resulting `Texture` into a `ConcurrentQueue` + `Wake()`.
4. On the simulation thread in `UpdateState`, assign `image.Texture = texture`.

---

## 4. Background Sleep & Multi-Mode Apps

- **Resident background sleep:** Call `window.Hide()`, release temporary caches, and call `Engine.WindowManager.Sleep()` to enter `Dormant` mode (detaches swapchain/surface, runs compacting GC, stops heartbeat). Call `window.Resume()` when woken via named-pipe IPC or a global hotkey.
- **Persistent scenes (`Scene.Persistent`):** Keep multiple app modes (like `Hex`'s Editor `DawnScene` and Terminal `DuskScene`) alive inside one window and switch between them instantaneously without tearing down state.

![Hex settings window](../guide/images/hex-settings.webp)

---

## Platform & Advanced Notes

- **File & Folder Dialogs:** `PlatformDialogs` (`OpenFile`, `OpenFolder`, `SaveFile`, `ConfirmAlert`) is currently implemented on **macOS only** (`PlatformDialogs.IsSupported` returns `false` on Windows, Linux, Android, and iOS). For cross-platform desktop apps, fall back to `UIFileBrowser` / `UIFileDialogs` (in-process UIX modal picker).
- **Window Tiling:** Right-clicking `TitleBar`'s maximize button (or calling `TitleBar.ShowTileMenu()`) opens a tiling menu (`LeftHalf`, `RightHalf`, `TopHalf`, `BottomHalf`, `CenterStage`, `Fill`) backed by `WindowManager.TileWindow`. Supported on Windows, macOS, and X11 (Windows 11 Snap Layouts hover stays intact; skipped cleanly on Wayland).
- **Windows:** Supports DWM dark mode, rounded corners, Acrylic/Mica/MicaAlt backdrops (`WindowsBackdrop.Request(...)` — see [`samples/AcrylicBank`](../../samples/AcrylicBank), [`samples/SalesDashboard`](../../samples/SalesDashboard), and [`samples/SystemMonitor`](../../samples/SystemMonitor)), taskbar progress/badges (`PlatformAttention`), and global hotkeys (`RegisterHotKey`).
- **macOS:** Forwards `ProxyPath`/`DocumentModified` to `NSWindow`, supports Finder file-drag handoff (`PlatformMacServices.BeginFileDrag`), Force Touch haptics (`IPlatformHaptics`), Low Power Mode (`IPlatformPower`), Dock menus (`IPlatformAttention.SetDockMenu`), and EDR/HDR display headroom (`WindowManager.PreferHdr`).
