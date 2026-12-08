using System.Collections.Concurrent;
using System.Globalization;
using System.Numerics;

using Horizon.Engine;
using Horizon.Platform;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace AcrylicBank;

public sealed class BankScene : Scene
{
    private sealed record Transaction(string Date, string Counterparty, string Category, string Status, decimal Amount, string RefCode);

    public override Camera ActiveCamera { get; protected set; }

    private readonly Camera2D camera;
    private readonly UICompositor compositor;
    private readonly UIModule module;
    private readonly Notifications notifications;

    private readonly StackPanel sidebar;
    private readonly Panel ledgerCard;
    private readonly Panel transferCard;
    private readonly Panel[] kpiCards;
    private readonly Button[] filterButtons;

    private readonly Readout balanceReadout;
    private readonly Readout vaultReadout;
    private readonly ProgressBar vaultProgress;
    private readonly SegmentBar allocationBar;
    private readonly Graph spendGraph;
    private readonly Table transactionsTable;

    private readonly Dropdown fromAccount;
    private readonly Dropdown toAccount;
    private readonly NumberBox amountBox;
    private readonly TextBox memoBox;

    private readonly StatusItem backdropStatus;
    private readonly StatusItem themeStatus;
    private readonly StatusItem syncStatus;

    private readonly List<Transaction> transactions =
    [
        new("2026-12-04", "Stripe Treasury Payout", "Income", "Settled", 18450.00m, "TX-90481"),
        new("2026-12-03", "AWS Cloud Services", "Infrastructure", "Settled", -2140.50m, "TX-90477"),
        new("2026-12-03", "Meridian Treasury Yield", "Interest", "Settled", 612.85m, "TX-90462"),
        new("2026-12-02", "Linear Orbit Inc.", "Software", "Settled", -384.00m, "TX-90451"),
        new("2026-12-02", "Wire Transfer - Zurich", "Wire", "Pending", -4250.00m, "TX-90440"),
        new("2026-12-01", "Payroll Direct Deposit", "Income", "Settled", 9200.00m, "TX-90425"),
        new("2026-11-30", "Harbour Co-Working", "Operations", "Settled", -1650.00m, "TX-90418"),
        new("2026-11-29", "Apple Developer Program", "Software", "Settled", -99.00m, "TX-90402"),
        new("2026-11-28", "Global Equities Dividend", "Income", "Settled", 1420.10m, "TX-90390")
    ];

    private readonly Dictionary<string, decimal> accounts = new()
    {
        ["Operating Checking (...4821)"] = 48_920.45m,
        ["Treasury Vault (...9104)"] = 78_000.00m,
        ["Equities Reserve (...3310)"] = 22_000.00m
    };

    private readonly ConcurrentQueue<Transaction> completedWires = new();
    private readonly float quitAfter;

    private string activeTheme;
    private string activeFilter = "All";
    private WindowsBackdrop.Kind requestedBackdrop;
    private bool backdropApplied;
    private bool backdropDirty = true;
    private float elapsed;
    private Vector2 lastViewport;

    public BankScene(string initialTheme = "acrylic_dark", WindowsBackdrop.Kind initialBackdrop = WindowsBackdrop.Kind.Acrylic, float quitAfterSeconds = 0.0f)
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
        var layout = module.LoadLayout("Assets/ui/bank.hor");

        // Bind layout parts authored in Assets/ui/bank.hor (editable in Hex)
        sidebar = layout.Get<StackPanel>("sidebar");
        kpiCards =
        [
            layout.Get<Panel>("balance_card"),
            layout.Get<Panel>("vault_card"),
            layout.Get<Panel>("alloc_card"),
            layout.Get<Panel>("pace_card")
        ];
        ledgerCard = layout.Get<Panel>("ledger_card");
        transferCard = layout.Get<Panel>("transfer_card");

        balanceReadout = layout.Get<Readout>("balance_val");
        balanceReadout.TextScale = 0.25f;
        balanceReadout.Unit = "USD";
        balanceReadout.UnitScale = 0.13f;

        var balanceBadge = layout.Get<Badge>("balance_badge");
        balanceBadge.Text = "+8.4% this month";
        balanceBadge.Icon = "arrow-up";
        balanceBadge.Tone = UIBadgeTone.Success;

        vaultReadout = layout.Get<Readout>("vault_val");
        vaultReadout.TextScale = 0.22f;
        vaultReadout.Unit = "/ $100k";
        vaultReadout.UnitScale = 0.13f;

        vaultProgress = layout.Get<ProgressBar>("vault_prog");
        vaultProgress.ShowText = false;

        allocationBar = layout.Get<SegmentBar>("alloc_bar");

        spendGraph = layout.Get<Graph>("spend_graph");
        spendGraph.Bars = 12;
        spendGraph.Count = 12;
        spendGraph.Top = 5000;
        spendGraph.Line = 3200;
        spendGraph.Budget = 3200;
        spendGraph.Boxed = true;
        float[] dailyOutflows = [1200, 840, 2900, 1450, 4100, 980, 1650, 2240, 3680, 1920, 2140, 4250];
        for (int i = 0; i < dailyOutflows.Length; i++)
            spendGraph.Set(i, dailyOutflows[i], dailyOutflows[i] * 1.08f);

        notifications = layout.Get<Notifications>("notifications");

        transactionsTable = layout.Get<Table>("transactions_table");
        transactionsTable.Columns =
        [
            new UITableColumn("Date", 104),
            new UITableColumn("Counterparty", 224),
            new UITableColumn("Category", 118),
            new UITableColumn("Status", 90),
            new UITableColumn("Amount", 132) { Align = 1.0f }
        ];
        transactionsTable.OnActivated = (row, _) => ShowReceiptDialog(row);
        transactionsTable.OnCellContextMenu = (row, _, point) =>
        {
            var menu = new Menu("Transaction");
            menu.Add("View Receipt", () => ShowReceiptDialog(row), icon: "file-text");
            menu.Add("Flag for Review", () => notifications.Show("Flagged transaction for compliance review.", "warning"), icon: "flag");
            ContextMenu.Show(module, point, menu);
        };

        fromAccount = layout.Get<Dropdown>("from_account");
        fromAccount.Options = [.. accounts.Keys];
        fromAccount.Index = 0;

        toAccount = layout.Get<Dropdown>("to_account");
        toAccount.Options = [.. accounts.Keys];
        toAccount.Index = 1;

        amountBox = layout.Get<NumberBox>("amount_box");
        amountBox.DragStep = 50.0f;

        memoBox = layout.Get<TextBox>("memo_box");
        layout.Get<Button>("send_btn").OnPressed = SubmitTransfer;

        // Wire menu bar
        var menuBar = layout.Get<MenuBar>("menu_bar");
        var accountsMenu = menuBar.AddMenu("Accounts");
        accountsMenu.Add("Refresh Balances", RefreshAll, "Ctrl+R", icon: "sync");
        accountsMenu.AddSeparator();
        accountsMenu.Add("Quit", () => Engine.WindowManager.Close(), "Alt+F4");

        var backdropMenu = menuBar.AddMenu("Backdrop");
        backdropMenu.Add("Windows Acrylic", () => SetBackdrop(WindowsBackdrop.Kind.Acrylic), icon: "sparkle")
            .IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.Acrylic;
        backdropMenu.Add("Windows Mica", () => SetBackdrop(WindowsBackdrop.Kind.Mica))
            .IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.Mica;
        backdropMenu.Add("Windows Mica Alt", () => SetBackdrop(WindowsBackdrop.Kind.MicaAlt))
            .IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.MicaAlt;
        backdropMenu.Add("Solid (No Backdrop)", () => SetBackdrop(WindowsBackdrop.Kind.None))
            .IsChecked = () => requestedBackdrop == WindowsBackdrop.Kind.None;

        var themeMenu = menuBar.AddMenu("Theme");
        AddThemeChoice(themeMenu, "Acrylic Dark", "acrylic_dark");
        AddThemeChoice(themeMenu, "Acrylic Light", "acrylic_light");
        AddThemeChoice(themeMenu, "Horizon", "horizon");
        AddThemeChoice(themeMenu, "Graphite", "graphite");
        AddThemeChoice(themeMenu, "Light", "light");

        // Wire sidebar nav & backdrop quick-toggles
        foreach (string id in new[] { "nav_overview", "nav_accounts", "nav_vault", "nav_transfers", "nav_statements" })
        {
            var btn = layout.Get<Button>(id);
            btn.OnPressed = () => notifications.Show($"Switched view to {btn.Label}", btn.Icon);
        }

        layout.Get<Button>("btn_acrylic").OnPressed = () => SetBackdrop(WindowsBackdrop.Kind.Acrylic);
        layout.Get<Button>("btn_mica").OnPressed = () => SetBackdrop(WindowsBackdrop.Kind.Mica);
        layout.Get<Button>("btn_solid").OnPressed = () => SetBackdrop(WindowsBackdrop.Kind.None);

        // Wire filter buttons
        filterButtons =
        [
            layout.Get<Button>("filter_all"),
            layout.Get<Button>("filter_cred"),
            layout.Get<Button>("filter_deb"),
            layout.Get<Button>("filter_pend")
        ];
        foreach (var btn in filterButtons)
        {
            var current = btn;
            current.OnPressed = () =>
            {
                activeFilter = current.Label;
                foreach (var b in filterButtons) b.Selected = ReferenceEquals(b, current);
                RebuildTransactionsTable();
            };
        }

        var statusBar = layout.Get<StatusBar>("status_bar");
        backdropStatus = statusBar.Add("Backdrop: Negotiating...");
        themeStatus = statusBar.Add($"Theme: {activeTheme}");
        syncStatus = statusBar.Add($"$(check) Synced {DateTime.Now:HH:mm:ss}", right: true);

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

        bool updated = false;
        while (completedWires.TryDequeue(out var tx))
        {
            transactions.Insert(0, tx);
            updated = true;
            notifications.Show($"Transfer settled: {tx.Counterparty} ({tx.Amount:+$#,##0.00;-$#,##0.00})", "check");
        }

        if (updated)
            RefreshAll();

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

    private void AddThemeChoice(Menu menu, string label, string themeId)
    {
        menu.Add(label, () =>
        {
            activeTheme = themeId;
            UISkins.Use("flat", themeId);
            themeStatus.Text = $"Theme: {themeId}";
            backdropDirty = true;
            WindowsBackdrop.LookChanged();
        }).IsChecked = () => activeTheme == themeId;
    }

    private void ApplyBackdropAndSurfaces()
    {
        backdropDirty = false;
        bool isLight = activeTheme is "acrylic_light" or "light";

        WindowsBackdrop.PreferSdr = true;
        WindowsBackdrop.CleanAcrylic = false;
        WindowsBackdrop.AcrylicTint = isLight
            ? new Vector4(0.95f, 0.97f, 1.0f, 0.42f)
            : new Vector4(0.08f, 0.10f, 0.14f, 0.48f);
        WindowsBackdrop.Request(requestedBackdrop);

        bool active = WindowsBackdrop.Active;
        backdropApplied = active;
        backdropStatus.Text = $"$(sparkle) Backdrop: {requestedBackdrop} ({WindowsBackdrop.State})";

        Vector4 baseBg = isLight ? new Vector4(0.94f, 0.96f, 0.99f, 1.0f) : new Vector4(0.08f, 0.10f, 0.14f, 1.0f);
        Vector4 cardBg = isLight ? new Vector4(0.99f, 0.995f, 1.0f, active ? 0.72f : 1.0f) : new Vector4(0.12f, 0.15f, 0.20f, active ? 0.66f : 0.98f);
        Vector4 railBg = isLight ? new Vector4(0.95f, 0.97f, 1.0f, active ? 0.52f : 0.96f) : new Vector4(0.09f, 0.11f, 0.16f, active ? 0.48f : 0.96f);
        Vector4 border = isLight ? new Vector4(0.10f, 0.20f, 0.35f, 0.14f) : new Vector4(0.75f, 0.85f, 1.0f, 0.14f);

        if (active)
        {
            float clearAlpha = requestedBackdrop == WindowsBackdrop.Kind.Acrylic ? 0.14f : 0.0f;
            Engine.Graphics.ClearColor = (baseBg * clearAlpha) with { W = clearAlpha };
        }
        else
        {
            Engine.Graphics.ClearColor = baseBg;
        }

        sidebar.Color = railBg;
        sidebar.Outline = border;
        foreach (var card in kpiCards)
        {
            card.Color = cardBg;
            card.Outline = border;
        }

        ledgerCard.Color = cardBg;
        ledgerCard.Outline = border;
        transferCard.Color = cardBg;
        transferCard.Outline = border;
        transferCard.Glass = active ? null : UIGlass.Frosted;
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
        float railWidth = Math.Clamp(viewport.X * 0.17f, 195.0f, 235.0f);
        float innerWidth = MathF.Max(420.0f, viewport.X - railWidth - 42.0f);
        float innerHeight = MathF.Max(320.0f, viewport.Y - 82.0f);

        sidebar.Size = new Vector2(railWidth, innerHeight);

        float kpiHeight = 118.0f;
        float kpiWidth = (innerWidth - 36.0f) / 4.0f;
        foreach (var card in kpiCards)
            card.Size = new Vector2(kpiWidth, kpiHeight);

        vaultProgress.Size = new Vector2(MathF.Max(80.0f, kpiWidth - 28.0f), 14.0f);
        allocationBar.Size = new Vector2(MathF.Max(80.0f, kpiWidth - 28.0f), 18.0f);
        spendGraph.Size = new Vector2(MathF.Max(80.0f, kpiWidth - 28.0f), 60.0f);

        float lowerHeight = MathF.Max(220.0f, innerHeight - kpiHeight - 14.0f);
        float transferWidth = Math.Clamp(innerWidth * 0.30f, 275.0f, 340.0f);
        float ledgerWidth = MathF.Max(300.0f, innerWidth - transferWidth - 14.0f);

        ledgerCard.Size = new Vector2(ledgerWidth, lowerHeight);
        transferCard.Size = new Vector2(transferWidth, lowerHeight);
        transactionsTable.Size = new Vector2(ledgerWidth - 32.0f, lowerHeight - 72.0f);

        float fieldWidth = MathF.Max(180.0f, transferWidth - 32.0f);
        fromAccount.Size = new Vector2(fieldWidth, 34.0f);
        toAccount.Size = new Vector2(fieldWidth, 34.0f);
        amountBox.Size = new Vector2(fieldWidth, 34.0f);
        memoBox.Size = new Vector2(fieldWidth, 34.0f);
    }

    private void RefreshAll()
    {
        decimal total = accounts.Values.Sum();
        decimal vault = accounts["Treasury Vault (...9104)"];

        balanceReadout.Clear().Add("$").Add((double)total, "N2");
        vaultReadout.Clear().Add("$").Add((double)vault, "N0");
        vaultProgress.Progress = Math.Clamp((float)(vault / 100_000.0m), 0.0f, 1.0f);

        allocationBar.Clear();
        allocationBar.Whole = (float)total;
        allocationBar.Add((float)accounts["Operating Checking (...4821)"], new Vector4(0.32f, 0.65f, 1.0f, 1.0f));
        allocationBar.Add((float)accounts["Treasury Vault (...9104)"], new Vector4(0.32f, 0.84f, 0.60f, 1.0f));
        allocationBar.Add((float)accounts["Equities Reserve (...3310)"], new Vector4(0.94f, 0.68f, 0.30f, 1.0f));

        RebuildTransactionsTable();
        syncStatus.Text = $"$(check) Synced {DateTime.Now:HH:mm:ss}";
    }

    private void RebuildTransactionsTable()
    {
        transactionsTable.Rows.Clear();
        var green = new Vector4(0.35f, 0.84f, 0.58f, 1.0f);
        var amber = new Vector4(0.96f, 0.74f, 0.32f, 1.0f);

        foreach (var tx in transactions)
        {
            bool include = activeFilter switch
            {
                "Credits" => tx.Amount > 0,
                "Debits" => tx.Amount < 0,
                "Pending" => tx.Status == "Pending",
                _ => true
            };

            if (!include) continue;

            string formatted = tx.Amount >= 0
                ? $"+${tx.Amount.ToString("N2", CultureInfo.InvariantCulture)}"
                : $"-${Math.Abs(tx.Amount).ToString("N2", CultureInfo.InvariantCulture)}";

            transactionsTable.Rows.Add(
            [
                new UITableCell(tx.Date, tag: tx),
                new UITableCell(tx.Counterparty),
                new UITableCell(tx.Category),
                new UITableCell(tx.Status, tx.Status == "Pending" ? amber : null),
                new UITableCell(formatted, tx.Amount > 0 ? green : null)
            ]);
        }

        transactionsTable.Refresh();
    }

    private void SubmitTransfer()
    {
        string from = fromAccount.Value;
        string to = toAccount.Value;
        decimal amount = (decimal)MathF.Max(0.0f, amountBox.Value);

        if (from == to || amount <= 0)
        {
            notifications.Show("Choose two different accounts and a positive amount.", "warning");
            return;
        }

        if (accounts[from] < amount)
        {
            notifications.Show("Insufficient balance in the source account.", "error");
            return;
        }

        accounts[from] -= amount;
        accounts[to] += amount;
        string memo = memoBox.Text.Trim();
        string label = memo.Length > 0 ? memo : $"Internal transfer to {to.Split(' ')[0]}";
        memoBox.Text = string.Empty;

        notifications.Show($"Submitting ${amount:N2} transfer...", "sync");

        _ = Task.Run(async () =>
        {
            await Task.Delay(450);
            completedWires.Enqueue(new Transaction(
                DateTime.Now.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture),
                label,
                "Transfer",
                "Settled",
                -amount,
                $"TX-{Random.Shared.Next(91000, 99999)}"));
            Engine.WindowManager.Wake();
        });
    }

    private void ShowReceiptDialog(int rowIndex)
    {
        if (rowIndex < 0 || rowIndex >= transactionsTable.Rows.Count)
            return;

        if (transactionsTable.Rows[rowIndex][0].Tag is not Transaction tx)
            return;

        UIDialog.Show(module,
            $"Receipt {tx.RefCode}",
            $"Date: {tx.Date}\nCounterparty: {tx.Counterparty}\nCategory: {tx.Category}\nStatus: {tx.Status}\nAmount: {tx.Amount:+$#,##0.00;-$#,##0.00}",
            new DialogChoice("Close"));
    }
}
