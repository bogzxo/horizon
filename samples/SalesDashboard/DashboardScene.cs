using System.Globalization;
using System.Numerics;

using Horizon.Engine;
using Horizon.Platform;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace SalesDashboard;

public sealed class DashboardScene : Scene
{
    private sealed class Deal(string account, string region, string stage, string owner, decimal acv, int prob, string closeDate)
    {
        public string Account { get; } = account;
        public string Region { get; } = region;
        public string Stage { get; set; } = stage;
        public string Owner { get; } = owner;
        public decimal Acv { get; } = acv;
        public int Probability { get; set; } = prob;
        public string CloseDate { get; } = closeDate;
    }

    public override Camera ActiveCamera { get; protected set; }

    private readonly Camera2D camera;
    private readonly UICompositor compositor;
    private readonly UIModule module;
    private readonly Notifications notifications;

    private readonly TabStrip tabs;
    private readonly Panel toolbarCard;
    private readonly Panel[] kpiCards;
    private readonly Panel revenueChartCard;
    private readonly Panel channelMixCard;
    private readonly Panel pipelineCard;

    private readonly Readout arrReadout;
    private readonly Readout bookingsReadout;
    private readonly ProgressBar quotaProgress;
    private readonly Readout winRateReadout;
    private readonly Meter winRateMeter;
    private readonly Readout cycleReadout;

    private readonly Graph monthlyGraph;
    private readonly SegmentBar channelSegmentBar;
    private readonly Meter[] channelMeters;
    private readonly Table pipelineTable;
    private readonly TextBox searchBox;
    private readonly ToggleButton liveFeedToggle;
    private readonly Selector themeSel;
    private readonly Selector backdropSel;

    private readonly StatusItem backdropStatus;
    private readonly StatusItem regionStatus;
    private readonly StatusItem feedStatus;

    private readonly List<Deal> deals =
    [
        new("Vanguard Robotics", "North America", "Negotiation", "M. Vance", 240_000m, 80, "2026-12-18"),
        new("Nordic Freight AG", "EMEA", "Proposal", "E. Lindholm", 185_000m, 65, "2026-12-22"),
        new("Kestrel BioLabs", "North America", "Commit", "J. Park", 310_000m, 90, "2026-12-12"),
        new("Kyoto Cloud Systems", "APAC", "Negotiation", "H. Sato", 160_000m, 75, "2026-12-29"),
        new("Alpine Energy Grid", "EMEA", "Discovery", "E. Lindholm", 125_000m, 40, "2027-01-15"),
        new("Meridian Logistics", "North America", "Closed-Won", "M. Vance", 215_000m, 100, "2026-12-01"),
        new("Southern Cross FinTech", "APAC", "Proposal", "H. Sato", 145_000m, 60, "2027-01-08"),
        new("Helios Semiconductors", "North America", "Commit", "J. Park", 290_000m, 85, "2026-12-19")
    ];

    private readonly float quitAfter;
    private string activeRegion = "Global";
    private string activeTheme;
    private WindowsBackdrop.Kind requestedBackdrop;
    private bool backdropApplied;
    private bool backdropDirty = true;
    private float elapsed;
    private Vector2 lastViewport;

    private float liveFeedTimer;
    private int liveDealCounter = 1;

    public DashboardScene(string initialTheme = "acrylic_slate", WindowsBackdrop.Kind initialBackdrop = WindowsBackdrop.Kind.Acrylic, float quitAfterSeconds = 0.0f)
    {
        activeTheme = initialTheme;
        requestedBackdrop = initialBackdrop;
        quitAfter = quitAfterSeconds;

        UISkins.Use("flat", activeTheme);

        camera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        ActiveCamera = camera;

        compositor = AddComponent(new UICompositor(camera));
        compositor.ResizesWindow = true;
        compositor.PopupGlass = UIGlass.Acrylic;

        module = compositor.CreateModule();
        var layout = module.LoadLayout("Assets/ui/dashboard.hor");

        // Bind layout parts authored in Assets/ui/dashboard.hor (editable in Hex)
        toolbarCard = layout.Get<Panel>("toolbar_card");
        kpiCards =
        [
            layout.Get<Panel>("arr_card"),
            layout.Get<Panel>("book_card"),
            layout.Get<Panel>("win_card"),
            layout.Get<Panel>("cycle_card")
        ];
        revenueChartCard = layout.Get<Panel>("revenue_chart_card");
        channelMixCard = layout.Get<Panel>("channel_mix_card");
        pipelineCard = layout.Get<Panel>("pipeline_card");

        notifications = layout.Get<Notifications>("notifications");
        var statusBar = layout.Get<StatusBar>("status_bar");
        backdropStatus = statusBar.Add("Backdrop: Negotiating...");
        regionStatus = statusBar.Add("Region: Global");
        feedStatus = statusBar.Add("Live Feed: Paused", right: true);

        tabs = layout.Get<TabStrip>("tabs");
        tabs.Tabs.Add(new StripTab { Title = "Executive Overview", Icon = "dashboard" });
        tabs.Tabs.Add(new StripTab { Title = "Pipeline Deals", Icon = "table" });
        tabs.Tabs.Add(new StripTab { Title = "Regional Targets", Icon = "globe" });
        tabs.Selected = 0;
        tabs.OnSelected = idx =>
        {
            tabs.Selected = idx;
            notifications.Show($"Switched to {tabs.Tabs[idx].Title}", tabs.Tabs[idx].Icon);
        };

        var regionSel = layout.Get<Selector>("region_sel");
        regionSel.OnChanged = r => { activeRegion = r; RefreshAll(); };

        backdropSel = layout.Get<Selector>("backdrop_sel");
        backdropSel.Value = requestedBackdrop switch
        {
            WindowsBackdrop.Kind.Mica => "Mica",
            WindowsBackdrop.Kind.MicaAlt => "MicaAlt",
            WindowsBackdrop.Kind.None => "Solid",
            _ => "Acrylic"
        };
        backdropSel.OnChanged = b => SetBackdrop(b switch
        {
            "Mica" => WindowsBackdrop.Kind.Mica,
            "MicaAlt" => WindowsBackdrop.Kind.MicaAlt,
            "Solid" => WindowsBackdrop.Kind.None,
            _ => WindowsBackdrop.Kind.Acrylic
        });

        themeSel = layout.Get<Selector>("theme_sel");
        themeSel.Value = activeTheme;
        themeSel.OnChanged = SetTheme;

        liveFeedToggle = layout.Get<ToggleButton>("live_toggle");
        liveFeedToggle.OnPressed = () =>
        {
            feedStatus.Text = liveFeedToggle.State ? "$(pulse) Live Feed: Active (2s)" : "Live Feed: Paused";
            if (liveFeedToggle.State)
                Engine.WindowManager.RequestTickIn(2.0f);
        };

        arrReadout = layout.Get<Readout>("arr_val");
        arrReadout.TextScale = 0.24f;
        arrReadout.Unit = "ARR";
        arrReadout.UnitScale = 0.13f;

        var arrBadge = layout.Get<Badge>("arr_badge");
        arrBadge.Text = "+18.2% YoY";
        arrBadge.Icon = "arrow-up";
        arrBadge.Tone = UIBadgeTone.Success;

        bookingsReadout = layout.Get<Readout>("book_val");
        bookingsReadout.TextScale = 0.23f;
        bookingsReadout.Unit = "/ $1.50M";
        bookingsReadout.UnitScale = 0.13f;

        quotaProgress = layout.Get<ProgressBar>("quota_prog");
        quotaProgress.ShowText = false;

        winRateReadout = layout.Get<Readout>("win_val");
        winRateReadout.TextScale = 0.24f;
        winRateReadout.Unit = "%";
        winRateReadout.UnitScale = 0.14f;
        winRateMeter = layout.Get<Meter>("win_meter");

        cycleReadout = layout.Get<Readout>("cycle_val");
        cycleReadout.TextScale = 0.24f;
        cycleReadout.Unit = "days";
        cycleReadout.UnitScale = 0.14f;

        var cycleBadge = layout.Get<Badge>("cycle_badge");
        cycleBadge.Text = "-3.1 days vs Q3";
        cycleBadge.Icon = "clock";
        cycleBadge.Tone = UIBadgeTone.Info;

        monthlyGraph = layout.Get<Graph>("monthly_graph");
        monthlyGraph.Bars = 12;
        monthlyGraph.Count = 12;
        monthlyGraph.Unit = "K";
        monthlyGraph.Boxed = true;

        channelSegmentBar = layout.Get<SegmentBar>("channel_seg");
        channelMeters =
        [
            layout.Get<Meter>("ch_meter_0"),
            layout.Get<Meter>("ch_meter_1"),
            layout.Get<Meter>("ch_meter_2"),
            layout.Get<Meter>("ch_meter_3")
        ];
        float[] shares = [0.48f, 0.27f, 0.16f, 0.09f];
        Vector4[] colors =
        [
            new(0.32f, 0.64f, 1.0f, 1.0f),
            new(0.34f, 0.84f, 0.60f, 1.0f),
            new(0.96f, 0.72f, 0.30f, 1.0f),
            new(0.76f, 0.52f, 0.96f, 1.0f)
        ];
        for (int i = 0; i < 4; i++)
        {
            channelMeters[i].Value = shares[i];
            channelMeters[i].Color = colors[i];
        }

        searchBox = layout.Get<TextBox>("search_box");
        searchBox.OnChanged = _ => RebuildPipelineTable();

        pipelineTable = layout.Get<Table>("pipeline_table");
        pipelineTable.Columns =
        [
            new UITableColumn("Account", 310),
            new UITableColumn("Region", 170),
            new UITableColumn("Stage", 160),
            new UITableColumn("Owner", 180),
            new UITableColumn("ACV", 150) { Align = 1.0f },
            new UITableColumn("Prob.", 100) { Align = 1.0f },
            new UITableColumn("Close Date", 160)
        ];
        pipelineTable.OnActivated = (row, _) => InspectDeal(row);
        pipelineTable.OnCellContextMenu = (row, _, point) =>
        {
            var menu = new Menu("Deal");
            menu.Add("Inspect Deal", () => InspectDeal(row), icon: "eye");
            menu.Add("Mark Closed-Won", () => MarkClosedWon(row), icon: "check");
            ContextMenu.Show(module, point, menu);
        };

        // Wire menu bar
        var menuBar = layout.Get<MenuBar>("menu_bar");
        var dashMenu = menuBar.AddMenu("Dashboard");
        dashMenu.Add("Recalculate Metrics", RefreshAll, "Ctrl+R", icon: "sync");
        dashMenu.AddSeparator();
        dashMenu.Add("Quit", () => Engine.WindowManager.Close(), "Alt+F4");

        var backdropMenu = menuBar.AddMenu("Backdrop");
        backdropMenu.Add("Acrylic", () => SetBackdrop(WindowsBackdrop.Kind.Acrylic)).IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.Acrylic;
        backdropMenu.Add("Mica", () => SetBackdrop(WindowsBackdrop.Kind.Mica)).IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.Mica;
        backdropMenu.Add("Mica Alt", () => SetBackdrop(WindowsBackdrop.Kind.MicaAlt)).IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.MicaAlt;
        backdropMenu.Add("Solid", () => SetBackdrop(WindowsBackdrop.Kind.None)).IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.None;

        var themeMenu = menuBar.AddMenu("Theme");
        AddThemeMenu(themeMenu, "Acrylic Slate", "acrylic_slate");
        AddThemeMenu(themeMenu, "Aero Glass (Glossy)", "aero_glass");
        AddThemeMenu(themeMenu, "Horizon", "horizon");
        AddThemeMenu(themeMenu, "Visual Studio", "visual_studio");
        AddThemeMenu(themeMenu, "Light", "light");

        WindowsBackdrop.Changed += OnBackdropChanged;
        RefreshAll();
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

        if (liveFeedToggle.State)
        {
            liveFeedTimer += dt;
            if (liveFeedTimer >= 2.0f)
            {
                liveFeedTimer = 0.0f;
                int amount = Random.Shared.Next(45, 195) * 1000;
                string region = activeRegion == "Global" ? "North America" : activeRegion;
                var incoming = new Deal($"Apex Systems #{liveDealCounter++}", region, "Commit", "A. Rivera", amount, 85, "2026-12-30");
                deals.Insert(0, incoming);
                RefreshAll();
                notifications.Show($"New Commit: {incoming.Account} (${amount:N0})", "sparkle");
            }

            Engine.WindowManager.RequestTickIn(2.0f - liveFeedTimer);
        }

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

    private void SetTheme(string themeId)
    {
        activeTheme = themeId;
        UISkins.Use("flat", themeId);
        backdropDirty = true;
        WindowsBackdrop.LookChanged();
    }

    private void AddThemeMenu(Menu menu, string label, string themeId)
    {
        menu.Add(label, () => { SetTheme(themeId); themeSel.Value = themeId; }).IsChecked = () => activeTheme == themeId;
    }

    private void ApplyBackdropAndSurfaces()
    {
        backdropDirty = false;
        bool isLight = activeTheme is "aero_glass" or "light";

        WindowsBackdrop.PreferSdr = true;
        WindowsBackdrop.CleanAcrylic = activeTheme == "aero_glass";
        WindowsBackdrop.AcrylicTint = isLight
            ? new Vector4(0.94f, 0.96f, 0.99f, 0.44f)
            : new Vector4(0.07f, 0.09f, 0.13f, 0.46f);
        WindowsBackdrop.Request(requestedBackdrop);

        bool active = WindowsBackdrop.Active;
        backdropApplied = active;
        backdropStatus.Text = $"$(sparkle) Backdrop: {requestedBackdrop} ({WindowsBackdrop.State})";

        Vector4 baseBg = isLight ? new Vector4(0.94f, 0.96f, 0.99f, 1.0f) : new Vector4(0.07f, 0.09f, 0.12f, 1.0f);
        Vector4 cardBg = isLight ? new Vector4(0.99f, 0.995f, 1.0f, active ? 0.76f : 1.0f) : new Vector4(0.11f, 0.14f, 0.19f, active ? 0.66f : 0.98f);
        Vector4 border = isLight ? new Vector4(0.14f, 0.26f, 0.42f, 0.20f) : new Vector4(0.74f, 0.84f, 1.0f, 0.14f);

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
        foreach (var c in kpiCards) { c.Color = cardBg; c.Outline = border; }
        revenueChartCard.Color = cardBg;
        revenueChartCard.Outline = border;
        channelMixCard.Color = cardBg;
        channelMixCard.Outline = border;
        pipelineCard.Color = cardBg;
        pipelineCard.Outline = border;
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
        float innerWidth = MathF.Max(640.0f, viewport.X - 32.0f);
        float innerHeight = MathF.Max(420.0f, viewport.Y - 82.0f);

        float kpiHeight = 108.0f;
        float kpiWidth = (innerWidth - 36.0f) / 4.0f;
        foreach (var card in kpiCards)
            card.Size = new Vector2(kpiWidth, kpiHeight);

        quotaProgress.Size = new Vector2(MathF.Max(80.0f, kpiWidth - 28.0f), 14.0f);
        winRateMeter.Size = new Vector2(MathF.Max(80.0f, kpiWidth - 28.0f), 10.0f);

        float midHeight = 196.0f;
        float chartWidth = innerWidth * 0.61f;
        float mixWidth = innerWidth - chartWidth - 12.0f;
        revenueChartCard.Size = new Vector2(chartWidth, midHeight);
        monthlyGraph.Size = new Vector2(MathF.Max(120.0f, chartWidth - 28.0f), 132.0f);
        channelMixCard.Size = new Vector2(mixWidth, midHeight);
        channelSegmentBar.Size = new Vector2(MathF.Max(120.0f, mixWidth - 28.0f), 16.0f);
        foreach (var m in channelMeters)
            m.Size = new Vector2(MathF.Max(120.0f, mixWidth - 28.0f), 8.0f);

        float pipeHeight = MathF.Max(180.0f, innerHeight - kpiHeight - midHeight - 118.0f);
        pipelineCard.Size = new Vector2(innerWidth, pipeHeight);
        pipelineTable.Size = new Vector2(innerWidth - 28.0f, pipeHeight - 66.0f);
    }

    private void RefreshAll()
    {
        var visible = deals.Where(d => activeRegion == "Global" || d.Region == activeRegion).ToList();
        decimal weighted = visible.Sum(d => d.Acv * d.Probability / 100.0m);
        decimal baseArr = activeRegion switch
        {
            "North America" => 2.64m,
            "EMEA" => 1.38m,
            "APAC" => 0.80m,
            _ => 4.82m
        };

        float scale = activeRegion == "Global" ? 1.0f : (float)(baseArr / 4.82m);
        decimal bookings = 1.10m * (decimal)scale + (weighted / 1_000_000m) * 0.25m;

        arrReadout.Clear().Add("$").Add((double)baseArr, "F2").Add("M");
        bookingsReadout.Clear().Add("$").Add((double)bookings, "F2").Add("M");
        quotaProgress.Progress = Math.Clamp((float)(bookings / (1.50m * (decimal)MathF.Max(0.25f, scale))), 0.0f, 1.0f);
        winRateReadout.Set(34.6 * (0.94 + scale * 0.06), "F1");
        winRateMeter.Value = Math.Clamp(0.346f * (0.94f + scale * 0.06f), 0.0f, 1.0f);
        cycleReadout.Set(21.4 + (1.0 - scale) * 4.0, "F1");

        float[] baseMonthly = [290, 320, 355, 340, 390, 410, 385, 430, 465, 440, 495, 520];
        for (int i = 0; i < 12; i++)
            monthlyGraph.Set(i, baseMonthly[i] * scale, baseMonthly[i] * scale * 1.06f);
        monthlyGraph.Top = 580.0f * scale;
        monthlyGraph.Line = 400.0f * scale;
        monthlyGraph.Budget = 400.0f * scale;

        channelSegmentBar.Clear();
        channelSegmentBar.Whole = 100.0f;
        channelSegmentBar.Add(48.0f, new Vector4(0.32f, 0.64f, 1.0f, 1.0f));
        channelSegmentBar.Add(27.0f, new Vector4(0.34f, 0.84f, 0.60f, 1.0f));
        channelSegmentBar.Add(16.0f, new Vector4(0.96f, 0.72f, 0.30f, 1.0f));
        channelSegmentBar.Add(9.0f, new Vector4(0.76f, 0.52f, 0.96f, 1.0f));

        regionStatus.Text = $"Region: {activeRegion}";
        RebuildPipelineTable();
    }

    private void RebuildPipelineTable()
    {
        pipelineTable.Rows.Clear();
        string query = searchBox.Text.Trim();
        var green = new Vector4(0.35f, 0.85f, 0.60f, 1.0f);

        foreach (var d in deals)
        {
            if (activeRegion != "Global" && d.Region != activeRegion)
                continue;
            if (query.Length > 0 && !d.Account.Contains(query, StringComparison.OrdinalIgnoreCase) && !d.Owner.Contains(query, StringComparison.OrdinalIgnoreCase))
                continue;

            pipelineTable.Rows.Add(
            [
                new UITableCell(d.Account, tag: d),
                new UITableCell(d.Region),
                new UITableCell(d.Stage, d.Stage == "Closed-Won" ? green : null),
                new UITableCell(d.Owner),
                new UITableCell($"${d.Acv.ToString("N0", CultureInfo.InvariantCulture)}"),
                new UITableCell($"{d.Probability}%"),
                new UITableCell(d.CloseDate)
            ]);
        }

        pipelineTable.Refresh();
    }

    private void InspectDeal(int row)
    {
        if (row < 0 || row >= pipelineTable.Rows.Count) return;
        if (pipelineTable.Rows[row][0].Tag is not Deal d) return;

        UIDialog.Show(module, d.Account,
            $"Region: {d.Region}\nStage: {d.Stage}\nOwner: {d.Owner}\nACV: ${d.Acv:N0}\nProbability: {d.Probability}%\nTarget Close: {d.CloseDate}",
            new DialogChoice("Close"));
    }

    private void MarkClosedWon(int row)
    {
        if (row < 0 || row >= pipelineTable.Rows.Count) return;
        if (pipelineTable.Rows[row][0].Tag is not Deal d) return;

        d.Stage = "Closed-Won";
        d.Probability = 100;
        RefreshAll();
        notifications.Show($"Closed-Won: {d.Account} (${d.Acv:N0})", "check");
    }
}
