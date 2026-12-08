using System.Numerics;
using System.Reflection;

using Horizon.Engine;
using Horizon.Platform;
using Horizon.Platform.Desktop;
using Horizon.Rendering;
using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

using Silk.NET.Maths;

namespace Horizon.Tests.UI;

/// <summary>
/// Headless unit tests for Safari-style fluid <see cref="TabStrip"/> interactions (neighbor spring reflow,
/// tear-off callbacks, horizontal precise-wheel overscroll) and <see cref="TitleBar"/> document proxy icon
/// and <see cref="TitleBar.CenterAccessory"/> layout.
/// </summary>
[Collection("UI focus restoration")]
public sealed class AppleTabsAndTitleBarTests : IDisposable
{
    private static UISkin MakeSkin() => new(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));

    private static (UICompositor Compositor, UIModule Module, UISkin Skin) MakeHost()
    {
        var skin = MakeSkin();
        var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
        typeof(UICompositor).GetField("skin", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(compositor, skin);
        var module = compositor.CreateModule();
        return (compositor, module, skin);
    }

    private sealed class InspectableTitleBar : TitleBar
    {
        public long Version => PaintVersion;
        public void Draw(UIDrawList list) => Paint(list);
    }

    private sealed class InspectableTabStrip : TabStrip
    {
        public long Version => PaintVersion;
        public void Draw(UIDrawList list) => Paint(list);
    }

    public AppleTabsAndTitleBarTests()
    {
        (UIWheel.Precise, UIWheel.Held, UIWheel.Gliding, UIWheel.Seconds) = (false, false, false, 1.0f / 120.0f);
    }

    public void Dispose()
    {
        (UIWheel.Precise, UIWheel.Held, UIWheel.Gliding, UIWheel.Seconds) = (false, false, false, 0.0f);
    }

    [Fact]
    public void TabStrip_hovering_a_resting_tab_does_not_shift_the_tabs_after_it()
    {
        var (_, module, skin) = MakeHost();
        var strip = module.AddComponent(new InspectableTabStrip
        {
            Size = new Vector2(600.0f, 32.0f),
            Selected = 0
        });
        strip.Tabs.Add(new StripTab { Title = "Alpha.cs" });
        strip.Tabs.Add(new StripTab { Title = "BetaDocument.cs" });
        strip.Tabs.Add(new StripTab { Title = "Gamma.cs" });
        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(600.0f, 32.0f)));

        UIRect restingHovered = strip.TabBounds(1), restingNext = strip.TabBounds(2);

        // The pointer over the middle tab, which is neither open, changed nor pinned
        strip.IsHovered = true;
        typeof(TabStrip).GetField("hoveredTab", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(strip, 1);

        Assert.Equal(restingHovered.Width, strip.TabBounds(1).Width, 3);
        Assert.Equal(restingNext.Min.X, strip.TabBounds(2).Min.X, 3);
        UIRect close = strip.CloseBounds(1);
        Assert.False(close.IsEmpty);
        Assert.True(close.Max.X <= strip.TabBounds(1).Max.X + 0.001f);
    }

    [Fact]
    public void TabStrip_move_and_drag_seed_neighbor_slide_offsets_and_settle_to_zero()
    {
        var (compositor, module, skin) = MakeHost();
        var strip = module.AddComponent(new InspectableTabStrip
        {
            Size = new Vector2(600.0f, 32.0f),
            Selected = 0
        });
        var first = new StripTab { Title = "Alpha.cs" };
        var second = new StripTab { Title = "BetaDocument.cs" };
        var third = new StripTab { Title = "Gamma.cs" };
        strip.Tabs.Add(first);
        strip.Tabs.Add(second);
        strip.Tabs.Add(third);

        int movedFrom = -1, movedTo = -1;
        strip.OnMoved = (from, to) => (movedFrom, movedTo) = (from, to);

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(600.0f, 32.0f)));

        // Programmatic Move seeds neighbor slideOffset so BetaDocument.cs glides left from its old X.
        float firstWidth = strip.TabBounds(0).Width;
        strip.Move(0, 1);
        Assert.Equal(0, movedFrom);
        Assert.Equal(1, movedTo);
        Assert.Equal(firstWidth, second.slideOffset, 2);

        long animatedVersion = strip.Version;
        strip.UpdateTree(1.0f / 60.0f);
        Assert.True(MathF.Abs(second.slideOffset) < firstWidth);
        Assert.NotEqual(animatedVersion, strip.Version);

        for (int i = 0; i < 60; i++)
            strip.UpdateTree(1.0f / 60.0f);
        Assert.Equal(0.0f, second.slideOffset);
        Assert.Equal(0.0f, second.slideVelocity);
        Assert.Equal(0.0f, first.slideOffset);

        // Interactive drag across neighbor midpoint swaps slots and seeds neighbor slideOffset + drop settle.
        UIRect slot0 = strip.TabBounds(0);
        UIRect slot1 = strip.TabBounds(1);
        strip.OnPointerDown(slot0.Center);
        strip.OnPointerDrag(new Vector2(slot1.Center.X + 8.0f, slot0.Center.Y));

        Assert.Same(second, strip.Tabs[1]);
        Assert.Same(first, strip.Tabs[0]);
        Assert.True(MathF.Abs(first.slideOffset) > 1.0f);

        // Release slightly off resting slot so the dropped tab glides into place.
        strip.OnPointerUp(new Vector2(slot1.Center.X + 18.0f, slot0.Center.Y));
        Assert.True(MathF.Abs(second.slideOffset) > 1.0f);

        var draw = new UIDrawList();
        draw.Begin(skin);
        strip.Draw(draw);
        draw.End();
        Assert.True(draw.Items.Length > 0);

        for (int i = 0; i < 90; i++)
            strip.UpdateTree(1.0f / 60.0f);
        Assert.Equal(0.0f, first.slideOffset);
        Assert.Equal(0.0f, second.slideOffset);

        // Reduced motion (AnimationSpeed == 0) snaps immediately without lingering offsets.
        compositor.AnimationSpeed = 0.0f;
        strip.Move(0, 1);
        Assert.Equal(0.0f, first.slideOffset);
        Assert.Equal(0.0f, second.slideOffset);
    }

    [Fact]
    public void TabStrip_tear_off_fires_move_cancel_and_drop_across_vertical_threshold()
    {
        var (_, module, skin) = MakeHost();
        var strip = module.AddComponent(new TabStrip
        {
            Size = new Vector2(500.0f, 32.0f),
            Selected = 0
        });
        strip.Tabs.Add(new StripTab { Title = "One.cs" });
        strip.Tabs.Add(new StripTab { Title = "Two.cs" });

        int moveCalls = 0, lastMoveTab = -1;
        Vector2 lastMovePoint = default;
        int cancelCalls = 0;
        int dropCalls = 0, droppedTab = -1;
        Vector2 droppedPoint = default;
        int selectedCalls = 0;

        strip.OnTearOffMove = (index, point) =>
        {
            moveCalls++;
            lastMoveTab = index;
            lastMovePoint = point;
        };
        strip.OnTearOffCancel = () => cancelCalls++;
        strip.OnTearOffDrop = (index, point) =>
        {
            dropCalls++;
            droppedTab = index;
            droppedPoint = point;
        };
        strip.OnSelected = _ => selectedCalls++;

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(new Vector2(0.0f, 100.0f), new Vector2(500.0f, 132.0f)));

        UIRect tab1 = strip.TabBounds(1);
        strip.OnPointerDown(tab1.Center);

        // Pull vertically below the 26-unit tear-off threshold.
        Vector2 outsideBelow = new(tab1.Center.X, strip.Bounds.Min.Y - 32.0f);
        strip.OnPointerDrag(outsideBelow);
        Assert.Equal(1, moveCalls);
        Assert.Equal(1, lastMoveTab);
        Assert.Equal(outsideBelow, lastMovePoint);

        // Return inside the 22-unit cancel band.
        strip.OnPointerDrag(new Vector2(tab1.Center.X, strip.Bounds.Min.Y - 10.0f));
        Assert.Equal(1, cancelCalls);

        // Pull above the upper tear-off threshold and release.
        Vector2 outsideAbove = new(tab1.Center.X + 12.0f, strip.Bounds.Max.Y + 36.0f);
        strip.OnPointerDrag(outsideAbove);
        Assert.Equal(2, moveCalls);
        strip.OnPointerUp(outsideAbove);
        strip.OnClick();

        Assert.Equal(1, dropCalls);
        Assert.Equal(1, droppedTab);
        Assert.Equal(outsideAbove, droppedPoint);
        Assert.Equal(0, selectedCalls);
    }

    [Fact]
    public void TabStrip_precise_wheel_overscroll_deflects_and_springs_back()
    {
        var (_, module, skin) = MakeHost();
        var strip = module.AddComponent(new InspectableTabStrip
        {
            Size = new Vector2(180.0f, 32.0f),
            Selected = 0,
            HideClippedTabs = false
        });
        strip.Tabs.Add(new StripTab { Title = "FirstDocument.cs" });
        strip.Tabs.Add(new StripTab { Title = "SecondDocument.cs" });
        strip.Tabs.Add(new StripTab { Title = "ThirdDocument.cs" });
        strip.Tabs.Add(new StripTab { Title = "FourthDocument.cs" });

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(180.0f, 32.0f)));

        float restingX = strip.TabBounds(0).Min.X;
        long restingVersion = strip.Version;

        UIWheel.Precise = true;
        UIWheel.Held = true;
        Assert.True(strip.OnScroll(1.0f));

        // Scrolling left at the start pulls tabs right via negative overscroll stretch.
        Assert.True(strip.OverscrollStretch < 0.0f);
        Assert.True(strip.TabBounds(0).Min.X > restingX);
        Assert.NotEqual(restingVersion, strip.Version);

        // Lifting fingers lets the overscroll spring settle back to zero.
        UIWheel.Held = false;
        for (int i = 0; i < 180; i++)
            strip.UpdateTree(1.0f / 60.0f);

        Assert.Equal(0.0f, strip.OverscrollStretch);
        Assert.Equal(restingX, strip.TabBounds(0).Min.X, 3);
    }

    [Fact]
    public void TitleBar_proxy_icon_exposes_bounds_and_handles_menu_drag_and_drop()
    {
        var (_, module, skin) = MakeHost();
        var bar = module.AddComponent(new InspectableTitleBar
        {
            Title = "Program.cs",
            ProxyIcon = "file",
            ProxyPath = "/workspace/Program.cs",
            DocumentModified = true,
            WindowButtons = false,
            PixelSized = false,
            Size = new Vector2(800.0f, 32.0f)
        });

        int menuCalls = 0;
        Vector2 menuPoint = default;
        int dragCalls = 0;
        string? draggedPath = null;
        int dropCalls = 0;
        string? droppedPath = null;
        Vector2 droppedPoint = default;

        bar.OnProxyMenu = point =>
        {
            menuCalls++;
            menuPoint = point;
        };
        bar.OnProxyDrag = (path, _) =>
        {
            dragCalls++;
            draggedPath = path;
        };
        bar.OnProxyDrop = (path, point) =>
        {
            dropCalls++;
            droppedPath = path;
            droppedPoint = point;
        };

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 32.0f)));

        var draw = new UIDrawList();
        draw.Begin(skin);
        bar.Draw(draw);
        draw.End();

        Assert.False(bar.ProxyBounds.IsEmpty);
        Assert.True(bar.Bounds.Contains(bar.ProxyBounds.Center));

        // Single click on proxy icon opens the ancestor menu.
        Vector2 press = bar.ProxyBounds.Center;
        bar.OnPointerDown(press);
        bar.OnPointerUp(press);
        bar.OnClick();
        Assert.Equal(1, menuCalls);
        Assert.Equal(press, menuPoint);

        // Right-clicking proxy icon also opens the ancestor menu.
        Assert.NotNull(bar.OnContextMenu);
        bar.OnContextMenu!(press);
        Assert.Equal(2, menuCalls);

        // Dragging past threshold invokes OnProxyDrag and OnProxyDrop without re-opening the menu.
        Vector2 release = press + new Vector2(24.0f, 4.0f);
        bar.OnPointerDown(press);
        bar.OnPointerDrag(press + new Vector2(12.0f, 2.0f));
        bar.OnPointerUp(release);
        bar.OnClick();

        Assert.Equal(1, dragCalls);
        Assert.Equal("/workspace/Program.cs", draggedPath);
        Assert.Equal(1, dropCalls);
        Assert.Equal("/workspace/Program.cs", droppedPath);
        Assert.Equal(release, droppedPoint);
        Assert.Equal(2, menuCalls);

        // Clearing ProxyIcon resets ProxyBounds to empty.
        bar.ProxyIcon = string.Empty;
        draw.Begin(skin);
        bar.Draw(draw);
        draw.End();
        Assert.True(bar.ProxyBounds.IsEmpty);
    }

    [Fact]
    public void TitleBar_title_and_proxy_stay_clear_of_CenterAccessory_and_recenter_when_hidden()
    {
        var (_, module, skin) = MakeHost();
        var bar = module.AddComponent(new InspectableTitleBar
        {
            Title = "Program.cs",
            Caption = "Hex",
            ProxyIcon = "file",
            WindowButtons = false,
            PixelSized = false,
            Size = new Vector2(800.0f, 32.0f)
        });
        var accessory = bar.Add(new Panel
        {
            Anchor = Origin.Center,
            Size = new Vector2(220.0f, 24.0f)
        });
        bar.CenterAccessory = accessory;

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 32.0f)));

        var draw = new UIDrawList();
        draw.Begin(skin);
        bar.Draw(draw);
        draw.End();

        // Accessory sits centred and title + proxy remain strictly to its left with clearance.
        Assert.Equal(bar.Bounds.Center.X, accessory.Bounds.Center.X, 1);
        Assert.False(bar.ProxyBounds.IsEmpty);
        Assert.False(bar.TitlePaintedBounds.IsEmpty);
        Assert.True(bar.ProxyBounds.Max.X <= accessory.Bounds.Min.X);
        Assert.True(bar.TitlePaintedBounds.Max.X <= accessory.Bounds.Min.X - 11.5f);

        // Hiding the CenterAccessory allows the title block to centre across the full bar.
        accessory.Visible = false;
        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 32.0f)));
        draw.Begin(skin);
        bar.Draw(draw);
        draw.End();

        Assert.Equal(bar.Bounds.Center.X, bar.TitlePaintedBounds.Center.X, 1);
    }

    [Fact]
    public void TabStrip_Glassy_emits_crystal_rim_with_invariant_quad_count_and_invalidates_PaintVersion()
    {
        var (_, module, skin) = MakeHost();
        skin.CornerRadius = 6.0f;
        skin.Palette.Panel = new Vector4(0.10f, 0.12f, 0.17f, 1.0f);
        skin.Palette.Text = new Vector4(0.92f, 0.94f, 0.98f, 1.0f);
        Assert.True(skin.Palette.IsDark);

        var strip = module.AddComponent(new InspectableTabStrip
        {
            Size = new Vector2(400.0f, 32.0f),
            Selected = 0
        });
        strip.Tabs.Add(new StripTab { Title = "One.cs" });
        strip.Tabs.Add(new StripTab { Title = "Two.cs" });

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(400.0f, 32.0f)));

        long plainVersion = strip.Version;
        var plainDraw = new UIDrawList();
        plainDraw.Begin(skin);
        strip.Draw(plainDraw);
        plainDraw.End();
        int plainQuads = plainDraw.Items.Length;

        strip.Glassy = true;
        Assert.NotEqual(plainVersion, strip.Version);

        var glassySelected0 = new UIDrawList();
        glassySelected0.Begin(skin);
        strip.Draw(glassySelected0);
        glassySelected0.End();

        // One deterministic concentric RoundOutline shape per non-elevated tab keeps quad counts invariant.
        Assert.Equal(plainQuads + 2, glassySelected0.Items.Length);

        uint expectedOpenRim = SpriteItem.PackColor(skin.Tokens.PopupGlassEdge);
        Assert.Contains(glassySelected0.Items.ToArray(), item => (item.Flags & SpriteItem.ShapeFlag) != 0 && item.Color == expectedOpenRim);

        strip.Selected = 1;
        var glassySelected1 = new UIDrawList();
        glassySelected1.Begin(skin);
        strip.Draw(glassySelected1);
        glassySelected1.End();

        Assert.Equal(glassySelected0.Items.Length, glassySelected1.Items.Length);
    }

    [Fact]
    public void TitleBar_proxy_hover_capsule_modified_dot_and_PaintVersion_update()
    {
        var (compositor, module, skin) = MakeHost();
        var bar = module.AddComponent(new InspectableTitleBar
        {
            Title = "Program.cs",
            ProxyIcon = "file",
            ProxyPath = "/workspace/Program.cs",
            DocumentModified = true,
            WindowButtons = false,
            PixelSized = false,
            Size = new Vector2(800.0f, 32.0f)
        });
        bar.OnProxyMenu = _ => { };

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 32.0f)));

        var unhoveredDraw = new UIDrawList();
        unhoveredDraw.Begin(skin);
        bar.Draw(unhoveredDraw);
        unhoveredDraw.End();

        uint accentPacked = SpriteItem.PackColor(skin.AccentColor);
        Assert.Contains(unhoveredDraw.Items.ToArray(), item => (item.Flags & SpriteItem.ShapeFlag) != 0 && item.Color == accentPacked);

        long unhoveredVersion = bar.Version;

        // Hover over the painted title block to trigger the interactive capsule pill and update PaintVersion.
        typeof(UIComponent).GetProperty(nameof(UIComponent.IsHovered))!.SetValue(bar, true);
        typeof(UICompositor).GetProperty(nameof(UICompositor.Pointer))!.SetValue(compositor, new UIPointer(module.ToWorld(bar.TitlePaintedBounds.Center), false));

        long hoveredVersion = bar.Version;
        Assert.NotEqual(unhoveredVersion, hoveredVersion);

        var hoveredDraw = new UIDrawList();
        hoveredDraw.Begin(skin);
        bar.Draw(hoveredDraw);
        hoveredDraw.End();

        uint hoverPacked = SpriteItem.PackColor(skin.HoverColor);
        Assert.Contains(hoveredDraw.Items.ToArray(), item => (item.Flags & SpriteItem.ShapeFlag) != 0 && item.Color == hoverPacked);
    }

    [Fact]
    public void MenuItem_IconColor_overrides_symbol_tint_in_MenuPanel()
    {
        var skin = MakeSkin();
        var customColor = new Vector4(0.25f, 0.85f, 0.45f, 1.0f);
        var menu = new Menu("File");
        var plain = menu.Add("Open", () => { }, shortcut: "Ctrl+O", icon: "pulse-dot");
        var colored = menu.Add("Run", () => { }, shortcut: "F5", icon: "pulse-dot", iconColor: customColor);

        Assert.Null(plain.IconColor);
        Assert.Equal(customColor, colored.IconColor);

        bool savedMotion = UIDrawList.Motion;
        try
        {
            UIDrawList.Motion = false;
            var panel = new MenuPanel(menu, skin, 0.0f, MenuPlacement.AtPoint, new UIRect(Vector2.Zero, Vector2.Zero), new UIRect(new Vector2(-400.0f), new Vector2(400.0f)));
            var list = new UIDrawList();
            list.Begin(skin, dt: 1.0f / 60.0f, clock: 1.0f);
            panel.Paint(list, new Vector2(float.NegativeInfinity));
            list.End();

            uint expectedPacked = SpriteItem.PackColor(customColor);
            Assert.Contains(list.Items.ToArray(), item => item.Color == expectedPacked);
        }
        finally
        {
            UIDrawList.Motion = savedMotion;
        }
    }

    [Fact]
    public void MenuItem_Tone_tints_icon_using_skin_palette_while_keeping_label_crisp()
    {
        var skin = MakeSkin();
        var menu = new Menu("Debug");
        menu.Add("Step", () => { }, icon: "pulse-dot", tone: UITone.Info);

        bool savedMotion = UIDrawList.Motion;
        try
        {
            UIDrawList.Motion = false;
            var panel = new MenuPanel(menu, skin, 0.0f, MenuPlacement.AtPoint, new UIRect(Vector2.Zero, Vector2.Zero), new UIRect(new Vector2(-400.0f), new Vector2(400.0f)));
            var list = new UIDrawList();
            list.Begin(skin, dt: 1.0f / 60.0f, clock: 1.0f);
            panel.Paint(list, new Vector2(float.NegativeInfinity));
            list.End();

            uint expectedIcon = SpriteItem.PackColor(skin.InfoColor);
            uint expectedText = SpriteItem.PackColor(skin.TextColor);
            Assert.Contains(list.Items.ToArray(), item => item.Color == expectedIcon);
            Assert.Contains(list.Items.ToArray(), item => item.Color == expectedText);
        }
        finally
        {
            UIDrawList.Motion = savedMotion;
        }
    }

    [Fact]
    public void TitleBar_maximize_right_click_opens_tile_menu_and_invokes_OnTile_while_preserving_OnProxyMenu()
    {
        var (_, module, skin) = MakeHost();
        var bar = module.AddComponent(new InspectableTitleBar
        {
            Title = "Program.cs",
            ProxyIcon = "file",
            ProxyPath = "/workspace/Program.cs",
            WindowButtons = true,
            PixelSized = false,
            Size = new Vector2(800.0f, 32.0f)
        });

        int proxyCalls = 0;
        bar.OnProxyMenu = _ => proxyCalls++;

        var tiled = new List<WindowTileKind>();
        bar.OnTile = kind => tiled.Add(kind);

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 32.0f)));

        var draw = new UIDrawList();
        draw.Begin(skin);
        bar.Draw(draw);
        draw.End();

        // Right-clicking the proxy icon still fires OnProxyMenu and does not open the tile menu.
        Assert.NotNull(bar.OnContextMenu);
        bar.OnContextMenu!(bar.ProxyBounds.Center);
        Assert.Equal(1, proxyCalls);
        Assert.Null(module.Popup);

        // Right-clicking the maximize button opens the tiling ContextMenu.
        bar.OnContextMenu!(bar.ButtonBounds(1).Center);
        var contextMenu = Assert.IsType<ContextMenu>(module.Popup);
        Menu shown = Assert.IsType<Menu>(contextMenu.Showing);

        Assert.Equal(7, shown.Items.Count);
        Assert.Equal("Tile Window Left", shown.Items[0].Label);
        Assert.Equal("Tile Window Right", shown.Items[1].Label);
        Assert.Equal("Tile Window Top", shown.Items[2].Label);
        Assert.Equal("Tile Window Bottom", shown.Items[3].Label);
        Assert.True(shown.Items[4].IsSeparator);
        Assert.Equal("Center Window", shown.Items[5].Label);
        Assert.Equal("Fill Working Area", shown.Items[6].Label);

        // Picking each item triggers OnTile with the matching WindowTileKind.
        foreach (MenuItem item in shown.Items)
        {
            if (!item.IsSeparator)
                item.OnPicked!.Invoke();
        }

        Assert.Equal(
            [
                WindowTileKind.LeftHalf,
                WindowTileKind.RightHalf,
                WindowTileKind.TopHalf,
                WindowTileKind.BottomHalf,
                WindowTileKind.CenterStage,
                WindowTileKind.Fill
            ],
            tiled);

        // Closing and calling ShowTileMenu directly opens the same menu without requiring OS window handles.
        contextMenu.Close();
        Assert.Null(module.Popup);

        bar.ShowTileMenu();
        var reopened = Assert.IsType<ContextMenu>(module.Popup);
        Assert.Same(shown, reopened.Showing);
        reopened.Close();

        // When WindowButtons is false, right-clicking the right end does not open the tile menu.
        bar.WindowButtons = false;
        bar.OnContextMenu!(bar.ButtonBounds(1).Center);
        Assert.Null(module.Popup);
    }

    [Fact]
    public void DesktopWindow_ComputeTileBounds_covers_all_tile_kinds_and_secondary_monitors()
    {
        var work = new Rectangle<int>(0, 28, 1920, 1012);

        Assert.Equal(new Rectangle<int>(0, 28, 960, 1012), DesktopWindow.ComputeTileBounds(work, WindowTileKind.LeftHalf));
        Assert.Equal(new Rectangle<int>(960, 28, 960, 1012), DesktopWindow.ComputeTileBounds(work, WindowTileKind.RightHalf));
        Assert.Equal(new Rectangle<int>(0, 28, 1920, 506), DesktopWindow.ComputeTileBounds(work, WindowTileKind.TopHalf));
        Assert.Equal(new Rectangle<int>(0, 534, 1920, 506), DesktopWindow.ComputeTileBounds(work, WindowTileKind.BottomHalf));
        Assert.Equal(new Rectangle<int>(0, 28, 1920, 1012), DesktopWindow.ComputeTileBounds(work, WindowTileKind.Fill));

        Rectangle<int> center = DesktopWindow.ComputeTileBounds(work, WindowTileKind.CenterStage);
        int expectedW = (int)MathF.Round(1920 * 0.80f);
        int expectedH = (int)MathF.Round(1012 * 0.86f);
        Assert.Equal(new Rectangle<int>((1920 - expectedW) / 2, 28 + (1012 - expectedH) / 2, expectedW, expectedH), center);

        // Odd-dimension secondary monitor left of primary leaves no 1px gap between halves.
        var secondary = new Rectangle<int>(-1365, -40, 1365, 767);
        Rectangle<int> left = DesktopWindow.ComputeTileBounds(secondary, WindowTileKind.LeftHalf);
        Rectangle<int> right = DesktopWindow.ComputeTileBounds(secondary, WindowTileKind.RightHalf);
        Assert.Equal(secondary.Origin.X, left.Origin.X);
        Assert.Equal(left.Origin.X + left.Size.X, right.Origin.X);
        Assert.Equal(secondary.Size.X, left.Size.X + right.Size.X);

        Rectangle<int> top = DesktopWindow.ComputeTileBounds(secondary, WindowTileKind.TopHalf);
        Rectangle<int> bottom = DesktopWindow.ComputeTileBounds(secondary, WindowTileKind.BottomHalf);
        Assert.Equal(secondary.Origin.Y, top.Origin.Y);
        Assert.Equal(top.Origin.Y + top.Size.Y, bottom.Origin.Y);
        Assert.Equal(secondary.Size.Y, top.Size.Y + bottom.Size.Y);
    }
}
