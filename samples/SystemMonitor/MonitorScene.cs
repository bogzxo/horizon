using System.Diagnostics;
using System.Numerics;
using System.Runtime.InteropServices;

using Horizon.Engine;
using Horizon.Platform;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace SystemMonitor;

public sealed class MonitorScene : Scene
{
    public override Camera ActiveCamera { get; protected set; }

    private readonly Camera2D camera;
    private readonly UICompositor compositor;
    private readonly Panel toolbarCard;
    private readonly Panel treeCard;
    private readonly Panel[] metricCards;
    private readonly Panel chartCard;
    private readonly Collapsible envSection;
    private readonly Collapsible backdropSection;

    private readonly TreeView subTree;
    private readonly Readout heapReadout;
    private readonly Readout wsReadout;
    private readonly Readout threadsReadout;
    private readonly Graph loadGraph;
    private readonly SegmentBar memSeg;
    private readonly ProgressBar cpuProgress;
    private readonly Label envInfo1;
    private readonly Label envInfo2;
    private readonly Label backdropInfo1;
    private readonly Label backdropInfo2;
    private readonly StatusItem backdropStatus;
    private readonly StatusItem sampleStatus;

    private readonly float[] history = new float[24];
    private readonly float quitAfter;

    private string activeTheme;
    private WindowsBackdrop.Kind requestedBackdrop;
    private bool cleanAcrylic;
    private bool backdropApplied;
    private bool backdropDirty = true;
    private float sampleTimer = 0.5f;
    private float elapsed;
    private int sampleIndex;
    private Vector2 lastViewport;

    public MonitorScene(string initialTheme = "aero_utility", WindowsBackdrop.Kind initialBackdrop = WindowsBackdrop.Kind.None, float quitAfterSeconds = 0.0f)
    {
        activeTheme = initialTheme;
        requestedBackdrop = initialBackdrop;
        quitAfter = quitAfterSeconds;

        UISkins.Use("flat", activeTheme);

        camera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        ActiveCamera = camera;

        compositor = AddComponent(new UICompositor(camera));
        compositor.ResizesWindow = true;
        compositor.PopupGlass = UIGlass.Frosted;

        var module = compositor.CreateModule();
        var layout = module.LoadLayout("Assets/ui/monitor.hor");

        toolbarCard = layout.Get<Panel>("toolbar_card");
        treeCard = layout.Get<Panel>("tree_card");
        metricCards =
        [
            layout.Get<Panel>("heap_card"),
            layout.Get<Panel>("ws_card"),
            layout.Get<Panel>("th_card")
        ];
        chartCard = layout.Get<Panel>("chart_card");

        subTree = layout.Get<TreeView>("sub_tree");
        subTree.Items =
        [
            new UITreeItem("Compute & Runtime", "cpu")
            {
                Expanded = true,
                Children =
                [
                    new UITreeItem($"Logical CPUs ({Environment.ProcessorCount})", "chip"),
                    new UITreeItem("ThreadPool Workers", "pulse"),
                    new UITreeItem("Simulation Loop (Event-Driven)", "clock")
                ]
            },
            new UITreeItem("Memory & GC", "database")
            {
                Expanded = true,
                Children =
                [
                    new UITreeItem("Managed Heap (Gen 0/1/2)", "layers"),
                    new UITreeItem("Native Working Set", "server")
                ]
            },
            new UITreeItem("Vulkan Graphics", "sparkle")
            {
                Expanded = true,
                Children =
                [
                    new UITreeItem("UIX Retained Picture", "window"),
                    new UITreeItem("WindowsBackdrop DWM", "mirror")
                ]
            }
        ];
        subTree.Refresh();

        heapReadout = layout.Get<Readout>("heap_val");
        heapReadout.TextScale = 0.24f;
        heapReadout.Unit = "MB";
        heapReadout.UnitScale = 0.13f;

        wsReadout = layout.Get<Readout>("ws_val");
        wsReadout.TextScale = 0.24f;
        wsReadout.Unit = "MB";
        wsReadout.UnitScale = 0.13f;

        threadsReadout = layout.Get<Readout>("th_val");
        threadsReadout.TextScale = 0.22f;
        threadsReadout.Unit = $"/ {Environment.ProcessorCount} CPUs";
        threadsReadout.UnitScale = 0.13f;

        var thBadge = layout.Get<Badge>("th_badge");
        thBadge.Text = "2 Hz Event-Driven";
        thBadge.Icon = "pulse";
        thBadge.Tone = UIBadgeTone.Success;

        loadGraph = layout.Get<Graph>("load_graph");
        loadGraph.Bars = history.Length;
        loadGraph.Count = history.Length;
        loadGraph.Top = 256.0f;
        loadGraph.Line = 180.0f;
        loadGraph.Budget = 180.0f;
        loadGraph.Unit = "MB";
        loadGraph.Boxed = true;

        memSeg = layout.Get<SegmentBar>("mem_seg");
        cpuProgress = layout.Get<ProgressBar>("cpu_prog");
        cpuProgress.ShowText = false;

        envSection = layout.Get<Collapsible>("env_section");
        envSection.Title = "Runtime Environment";
        envSection.Expanded = true;
        envInfo1 = layout.Get<Label>("env_info_1");
        envInfo2 = layout.Get<Label>("env_info_2");
        envInfo1.Text = $"Framework: {RuntimeInformation.FrameworkDescription}  |  OS: {RuntimeInformation.OSDescription}";

        backdropSection = layout.Get<Collapsible>("backdrop_section");
        backdropSection.Title = "WindowsBackdrop Diagnostics";
        backdropSection.Expanded = true;
        backdropInfo1 = layout.Get<Label>("backdrop_info_1");
        backdropInfo2 = layout.Get<Label>("backdrop_info_2");

        // Toolbar buttons & theme selector
        layout.Get<Button>("btn_acrylic").OnPressed = () => { cleanAcrylic = false; SetBackdrop(WindowsBackdrop.Kind.Acrylic); };
        layout.Get<Button>("btn_clean").OnPressed = () => { cleanAcrylic = true; SetBackdrop(WindowsBackdrop.Kind.Acrylic); };
        layout.Get<Button>("btn_mica").OnPressed = () => { cleanAcrylic = false; SetBackdrop(WindowsBackdrop.Kind.Mica); };
        layout.Get<Button>("btn_solid").OnPressed = () => { cleanAcrylic = false; SetBackdrop(WindowsBackdrop.Kind.None); };

        var themeSel = layout.Get<Selector>("theme_sel");
        themeSel.Value = activeTheme;
        themeSel.OnChanged = t =>
        {
            activeTheme = t;
            UISkins.Use("flat", t);
            backdropDirty = true;
            WindowsBackdrop.LookChanged();
        };

        layout.Get<Button>("gc_btn").OnPressed = () =>
        {
            GC.Collect();
            SampleMetrics();
        };

        var menuBar = layout.Get<MenuBar>("menu_bar");
        var file = menuBar.AddMenu("Monitor");
        file.Add("Sample Now", SampleMetrics, "F5", icon: "sync");
        file.Add("Force GC Collect", () => { GC.Collect(); SampleMetrics(); }, icon: "trash");
        file.AddSeparator();
        file.Add("Quit", () => Engine.WindowManager.Close(), "Alt+F4");

        var statusBar = layout.Get<StatusBar>("status_bar");
        backdropStatus = statusBar.Add("Backdrop: ...");
        sampleStatus = statusBar.Add("Sampling every 0.5s via RequestTickIn", right: true);

        WindowsBackdrop.Changed += OnBackdropChanged;

        // Pre-seed history so the graph looks populated on frame 1
        SampleMetrics();
        for (int i = 0; i < history.Length; i++)
        {
            float v = history[^1] * (0.78f + 0.22f * MathF.Sin(i * 0.45f));
            history[i] = v;
            loadGraph.Set(i, v, v);
        }
    }

    public override void PostInit()
    {
        base.PostInit();
        ApplyBackdropAndSurfaces();
    }

    public override void UpdateState(float dt)
    {
        Vector2 viewport = Engine.WindowManager.ViewportSize;
        if (viewport != camera.ViewSize && viewport.X > 0.0f && viewport.Y > 0.0f)
            camera.ViewSize = viewport;

        base.UpdateState(dt);

        if (quitAfter > 0.0f)
        {
            elapsed += dt;
            if (elapsed >= quitAfter)
            {
                Engine.WindowManager.Close();
                return;
            }
        }

        sampleTimer += dt;
        if (sampleTimer >= 0.5f)
        {
            sampleTimer = 0.0f;
            SampleMetrics();
        }

        // Wake cleanly in 0.5s without polling continuously
        Engine.WindowManager.RequestTickIn(MathF.Max(0.05f, 0.5f - sampleTimer));

        if (backdropDirty || WindowsBackdrop.Active != backdropApplied)
            ApplyBackdropAndSurfaces();

        FitLayout();
    }

    protected override void DisposeOther()
    {
        WindowsBackdrop.Changed -= OnBackdropChanged;
        WindowsBackdrop.Request(WindowsBackdrop.Kind.None);
        base.DisposeOther();
    }

    private void OnBackdropChanged()
    {
        backdropDirty = true;
        Engine.WindowManager.Wake();
    }

    private void SetBackdrop(WindowsBackdrop.Kind kind)
    {
        requestedBackdrop = kind;
        backdropDirty = true;
        ApplyBackdropAndSurfaces();
    }

    private void SampleMetrics()
    {
        float managedMb = GC.GetTotalMemory(false) / (1024.0f * 1024.0f);
        float workingMb = Process.GetCurrentProcess().WorkingSet64 / (1024.0f * 1024.0f);
        int threads = ThreadPool.ThreadCount;

        heapReadout.Set(managedMb, "F1");
        wsReadout.Set(workingMb, "F1");
        threadsReadout.Set(threads);

        Array.Copy(history, 1, history, 0, history.Length - 1);
        history[^1] = workingMb;
        float top = MathF.Max(128.0f, MathF.Ceiling(workingMb * 1.4f / 32.0f) * 32.0f);
        loadGraph.Top = top;
        loadGraph.Line = top * 0.72f;
        loadGraph.Budget = top * 0.72f;
        for (int i = 0; i < history.Length; i++)
            loadGraph.Set(i, history[i], history[i] * 1.05f);

        memSeg.Clear();
        memSeg.Whole = MathF.Max(1.0f, workingMb);
        memSeg.Add(managedMb, new Vector4(0.24f, 0.68f, 0.36f, 1.0f));
        memSeg.Add(MathF.Max(0.0f, workingMb - managedMb), new Vector4(0.32f, 0.60f, 0.94f, 1.0f));

        float load = 0.28f + 0.14f * MathF.Sin(sampleIndex++ * 0.6f);
        cpuProgress.Progress = Math.Clamp(load, 0.05f, 0.95f);

        envInfo2.Text = $"GC Collections: Gen0={GC.CollectionCount(0)}  Gen1={GC.CollectionCount(1)}  Gen2={GC.CollectionCount(2)}";
        backdropInfo1.Text = $"Requested: {WindowsBackdrop.Requested}  |  CleanAcrylic: {WindowsBackdrop.CleanAcrylic}  |  State: {WindowsBackdrop.State}";
        backdropInfo2.Text = $"Active: {WindowsBackdrop.Active}  |  Desired: {WindowsBackdrop.Desired}  |  WantsAlpha: {WindowsBackdrop.WantsAlpha}";
        sampleStatus.Text = $"$(pulse) Sample #{sampleIndex}  ({DateTime.Now:HH:mm:ss})";
    }

    private void ApplyBackdropAndSurfaces()
    {
        backdropDirty = false;
        bool isLight = activeTheme is "aero_utility" or "light";

        WindowsBackdrop.PreferSdr = true;
        WindowsBackdrop.CleanAcrylic = cleanAcrylic;
        WindowsBackdrop.AcrylicTint = isLight
            ? new Vector4(0.94f, 0.96f, 0.99f, 0.40f)
            : new Vector4(0.08f, 0.10f, 0.14f, 0.46f);
        WindowsBackdrop.Request(requestedBackdrop);

        bool active = WindowsBackdrop.Active;
        backdropApplied = active;
        backdropStatus.Text = $"$(sparkle) Backdrop: {requestedBackdrop} ({WindowsBackdrop.State})";

        Vector4 baseBg = isLight ? new Vector4(0.94f, 0.96f, 0.99f, 1.0f) : new Vector4(0.08f, 0.10f, 0.14f, 1.0f);
        Vector4 cardBg = isLight ? new Vector4(0.99f, 0.995f, 1.0f, active ? 0.76f : 1.0f) : new Vector4(0.12f, 0.15f, 0.20f, active ? 0.66f : 0.98f);
        Vector4 border = isLight ? new Vector4(0.24f, 0.36f, 0.52f, 0.26f) : new Vector4(0.75f, 0.85f, 1.0f, 0.14f);

        if (active)
        {
            float clearAlpha = requestedBackdrop == WindowsBackdrop.Kind.Acrylic ? 0.14f : 0.0f;
            Engine.Graphics.ClearColor = (baseBg * clearAlpha) with { W = clearAlpha };
        }
        else
        {
            Engine.Graphics.ClearColor = baseBg;
        }

        toolbarCard.Color = cardBg;
        toolbarCard.Outline = border;
        treeCard.Color = cardBg;
        treeCard.Outline = border;
        foreach (var c in metricCards) { c.Color = cardBg; c.Outline = border; }
        chartCard.Color = cardBg;
        chartCard.Outline = border;
        envSection.Color = cardBg;
        envSection.Outline = border;
        backdropSection.Color = cardBg;
        backdropSection.Outline = border;
    }

    private void FitLayout()
    {
        Vector2 rawViewport = Engine.WindowManager.ViewportSize;
        if (rawViewport.X <= 0 || rawViewport.Y <= 0)
            return;

        Vector2 viewport = rawViewport / MathF.Max(0.01f, compositor.UIScale);
        if (viewport == lastViewport)
            return;

        lastViewport = viewport;
        float innerWidth = MathF.Max(600.0f, viewport.X - 28.0f);
        float innerHeight = MathF.Max(420.0f, viewport.Y - 134.0f);

        float treeWidth = Math.Clamp(innerWidth * 0.25f, 220.0f, 280.0f);
        float rightWidth = MathF.Max(340.0f, innerWidth - treeWidth - 12.0f);

        treeCard.Size = new Vector2(treeWidth, innerHeight);
        subTree.Size = new Vector2(treeWidth - 24.0f, innerHeight - 54.0f);

        float cardWidth = (rightWidth - 24.0f) / 3.0f;
        foreach (var c in metricCards)
            c.Size = new Vector2(cardWidth, 96.0f);

        chartCard.Size = new Vector2(rightWidth, 244.0f);
        loadGraph.Size = new Vector2(rightWidth - 28.0f, 108.0f);
        memSeg.Size = new Vector2(rightWidth - 28.0f, 16.0f);
        cpuProgress.Size = new Vector2(rightWidth - 28.0f, 22.0f);
    }
}
