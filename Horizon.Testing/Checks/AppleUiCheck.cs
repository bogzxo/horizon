using System;
using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;

using Button = Horizon.UI.Components.Button;

namespace Horizon.Testing.Checks;

/// <summary>
/// Self-driving check for velocity-preserving springs, concentric radii, title-bar document proxy and centre
/// accessory slots, Safari-style fluid tab dragging and tear-off callbacks, and top-anchored sheet dialogs with
/// head-shake feedback.
/// </summary>
internal sealed class AppleUiCheck : Scene, ISelfCheck
{
    public override Camera ActiveCamera { get; protected set; }

    private readonly UICompositor _compositor;
    private readonly UISelfTest _test = new();

    private UIModule _module = null!;
    private TitleBar _bar = null!;
    private Panel _pill = null!;
    private TabStrip _tabs = null!;
    private Panel _drawer = null!;
    private UIDialog? _sheet;

    private int _proxyMenus;
    private string? _proxyDroppedPath;
    private int _tabsMoved;
    private int _tornOffTab = -1;

    public bool Finished => _test.Finished;
    public int Failed => _test.Failed;
    public int Count => _test.Count;

    public AppleUiCheck()
    {
        var camera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        ActiveCamera = camera;
        _compositor = AddComponent(new UICompositor(camera, UICompositor.DEFAULT_SKIN_DIRECTORY, UICompositor.DEFAULT_SKIN_FILE));
        _compositor.PopupGlass = UIGlass.Clear;
        _compositor.PointerSource = () => _test.Pointer;
    }

    public override void PostInit()
    {
        base.PostInit();
        Engine.Graphics.ClearColor = new Vector4(0.10f, 0.12f, 0.16f, 1.0f);

        Build();
        Script(_test);
    }

    private void Build()
    {
        _module = _compositor.CreateModule();

        _bar = _module.AddComponent(new TitleBar
        {
            Anchor = Origin.Top,
            Pivot = Origin.Top,
            Fill = UIFill.Horizontal,
            Title = "PlayerController.cs",
            Caption = "Hex",
            ProxyIcon = "file-code",
            ProxyPath = "/workspace/src/PlayerController.cs",
            DocumentModified = true,
            OnProxyMenu = _ => _proxyMenus++,
            OnProxyDrag = (_, _) => { },
            OnProxyDrop = (path, _) => _proxyDroppedPath = path
        });

        _pill = _bar.Add(new Panel
        {
            Anchor = Origin.Center,
            Pivot = Origin.Center,
            Size = new Vector2(180.0f, 22.0f),
            Radius = 11.0f,
            Glass = _compositor.PopupGlass,
            Color = new Vector4(0.16f, 0.20f, 0.28f, 0.72f)
        });
        _pill.Add(new Label("Building 14/18") { Anchor = Origin.Center, TextScale = 0.22f });
        _bar.CenterAccessory = _pill;

        _tabs = _module.AddComponent(new TabStrip
        {
            Anchor = Origin.Top,
            Pivot = Origin.Top,
            Fill = UIFill.Horizontal,
            Position = new Vector2(0.0f, -48.0f),
            Selected = 0,
            OnMoved = (_, _) => _tabsMoved++,
            OnTearOffDrop = (idx, _) => _tornOffTab = idx
        });
        _tabs.Tabs.Add(new StripTab { Title = "Alpha.cs", Icon = "file-code" });
        _tabs.Tabs.Add(new StripTab { Title = "Beta.cs", Icon = "file-code" });
        _tabs.Tabs.Add(new StripTab { Title = "Gamma.cs", Icon = "file-code" });

        _drawer = _module.AddComponent(new Panel
        {
            Anchor = Origin.Left,
            Pivot = Origin.Left,
            Size = new Vector2(200.0f, 260.0f),
            Slide = UISlide.Left,
            SlideTime = 0.14f,
            Radius = UICorners.Concentric(16.0f, 4.0f),
            Glass = _compositor.PopupGlass,
            Color = new Vector4(0.14f, 0.16f, 0.22f, 0.78f)
        });
        _drawer.Add(new Button("Action") { Anchor = Origin.Center, Size = new Vector2(120.0f, 36.0f) });
    }

    private void Script(UISelfTest test)
    {
        test.Wait();

        test.Check("springs: UISpring converges, preserves mid-flight velocity and allocates zero bytes", () =>
        {
            var spring = new UISpring(0.0f);
            spring.SetTarget(1.0f);
            for (int i = 0; i < 6; i++)
                spring.Step(1.0f / 60.0f, 0.22f, 0.85f);
            float midPos = spring.Value;
            float midVel = spring.Velocity;
            spring.SetTarget(0.0f);
            bool keptState = MathF.Abs(spring.Value - midPos) < 0.0001f && MathF.Abs(spring.Velocity - midVel) < 0.0001f;

            long before = GC.GetAllocatedBytesForCurrentThread();
            var twoD = new UISpring2D();
            twoD.Snap(Vector2.Zero);
            twoD.SetTarget(new Vector2(100.0f, -50.0f));
            for (int i = 0; i < 240; i++)
            {
                spring.Step(1.0f / 60.0f, 0.22f, 0.85f);
                twoD.Step(1.0f / 60.0f, 0.22f, 0.85f);
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;

            return keptState && spring.IsSettled && twoD.IsSettled
                && MathF.Abs(spring.Value) < 0.001f
                && Vector2.Distance(twoD.Value, new Vector2(100.0f, -50.0f)) < 0.01f
                && allocated == 0
                && MathF.Abs(UICorners.Concentric(16.0f, 4.0f) - 12.0f) < 0.001f;
        });

        test.Check("titlebar: proxy icon sits clear of centre accessory pill", () =>
            !_bar.ProxyBounds.IsEmpty
            && _bar.TitlePaintedBounds.Max.X <= _pill.Bounds.Min.X + 0.5f);

        test.Click(() => _module.ToWorld(_bar.ProxyBounds.Center));
        test.Wait();
        test.Check("titlebar: clicking document proxy icon opens ancestor menu callback", () => _proxyMenus == 1);

        test.Drag(
            () => _module.ToWorld(_bar.ProxyBounds.Center),
            () => _module.ToWorld(_bar.ProxyBounds.Center + new Vector2(0.0f, -120.0f)));
        test.Wait();
        test.Check("titlebar: dragging document proxy icon delivers path on drop", () =>
            _proxyDroppedPath == "/workspace/src/PlayerController.cs");

        test.Run(() => _pill.Visible = false);
        test.Wait();
        test.Check("titlebar: hiding centre accessory recentres title cleanly", () =>
            !_bar.ProxyBounds.IsEmpty && _bar.TitlePaintedBounds.Width > 20.0f);

        test.Drag(
            () => _module.ToWorld(_tabs.TabBounds(0).Center),
            () => _module.ToWorld(_tabs.TabBounds(1).Center + new Vector2(36.0f, 0.0f)));
        test.Settle(0.25f);
        test.Check("tabs: fluid drag swaps tabs and settles back to slot", () =>
            _tabsMoved >= 1 && _tabs.Tabs[0].Title != "Alpha.cs");

        test.Drag(
            () => _module.ToWorld(_tabs.TabBounds(0).Center),
            () => _module.ToWorld(_tabs.TabBounds(0).Center + new Vector2(20.0f, -80.0f)));
        test.Wait();
        test.Check("tabs: dragging tab vertically outside strip triggers tear-off drop", () => _tornOffTab == 0);

        test.Run(() => _drawer.Show(false));
        test.Settle(0.04f);
        test.Run(() => _drawer.Show(true));
        test.WaitFor(() => !_drawer.Sliding && _drawer.Shown && MathF.Abs(_drawer.SlideAmount - 1.0f) < 0.01f, 1.5f);
        test.Check("drawer: mid-slide reversal settles smoothly back to open", () =>
            !_drawer.Sliding && _drawer.Visible && MathF.Abs(_drawer.SlideAmount - 1.0f) < 0.01f);

        test.Run(() =>
        {
            _sheet = UIDialog.ShowSheet(_module, "Save changes?", "Your document has unsaved edits.",
                new DialogChoice("Save"),
                new DialogChoice("Cancel"));
        });
        test.Settle(0.25f);
        test.Check("sheet: ShowSheet unfurls from top under TitleBar", () =>
            _sheet is { IsOpen: true, IsSheet: true } && _sheet.Card.Anchor == Origin.Top);

        test.Run(() => _sheet?.Shake());
        test.Settle(0.45f);
        test.Check("sheet: head-shake settles back to zero horizontal offset", () =>
            _sheet is { IsOpen: true } && MathF.Abs(_sheet.Card.VisualOffset.X) < 0.05f);

        test.Run(() => _sheet?.Close());
        test.Settle(0.2f);
        test.Check("sheet: closes cleanly", () => _sheet is { IsOpen: false });
    }

    public override void UpdateState(float dt)
    {
        base.UpdateState(dt);
        _test.Update(dt);
    }
}
