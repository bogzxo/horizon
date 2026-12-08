using System.Collections.Concurrent;
using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Skinning;

namespace HelloDesktopApp;

/// <summary>
/// A minimal event-driven desktop application using Horizon.UI (UIX), HIDL layouts,
/// custom window chrome, and safe background-thread updates.
/// </summary>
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
        // Use the built-in procedural flat skin suited for desktop tools.
        UISkins.Use("flat");

        camera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        ActiveCamera = camera;

        compositor = AddComponent(new UICompositor(camera));
        compositor.ResizesWindow = true;

        var module = compositor.CreateModule();
        var layout = module.LoadLayout("Assets/layout.hor");

        input = layout.Get<TextBox>("input");
        tasks = layout.Get<ListBox>("tasks");
        items.AddRange(tasks.Items);

        // Wire controls by name—no XAML data binding needed.
        layout.Get<Button>("add_btn").OnPressed = AddCurrentInput;
        layout.Get<Button>("sync_btn").OnPressed = StartBackgroundJob;
        input.OnSubmitted = _ => AddCurrentInput();

        // Populate the menu bar inside the custom title bar.
        var menuBar = layout.Get<MenuBar>("menu");
        var fileMenu = menuBar.AddMenu("File");
        fileMenu.Add("Clear tasks", ClearTasks, "Ctrl+Shift+Delete")
            .IsEnabled = () => items.Count > 0;
        fileMenu.AddSeparator();
        fileMenu.Add("Quit", () => Engine.WindowManager.Close(), "Alt+F4");

        // Populate the bottom status bar.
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

        // Drain results posted from worker threads on the simulation/UI thread.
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
        if (text.Length == 0)
            return;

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

        // Never mutate UI components from a background thread.
        // Enqueue the result and wake the sleeping application window.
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
