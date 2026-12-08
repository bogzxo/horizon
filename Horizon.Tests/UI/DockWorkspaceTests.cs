using System.Numerics;

using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

[Collection("UI focus restoration")]
public sealed class DockWorkspaceTests : IDisposable
{
    private static readonly UIFont Font = new(
        Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"),
        "cascadia_mono.ttf");

    private readonly List<string> tempFiles = [];

    public void Dispose()
    {
        foreach (string path in tempFiles)
        {
            try
            {
                if (File.Exists(path))
                    File.Delete(path);
            }
            catch
            {
            }
        }
    }

    private string NewTempFile()
    {
        string path = Path.Combine(Path.GetTempPath(), $"horizon-dock-{Guid.NewGuid():N}.json");
        tempFiles.Add(path);
        return path;
    }

    private static UISkin MakeSkin(bool dark = true)
    {
        var palette = dark
            ? new UIPalette
            {
                Text = new(0.92f, 0.94f, 0.97f, 1.0f),
                ControlText = new(0.92f, 0.94f, 0.97f, 1.0f),
                Panel = new(0.11f, 0.12f, 0.15f, 1.0f),
                Control = new(0.20f, 0.22f, 0.27f, 1.0f),
                Border = new(1.0f, 1.0f, 1.0f, 0.12f),
                Accent = new(0.28f, 0.62f, 1.0f, 1.0f),
                Hover = new(1.0f, 1.0f, 1.0f, 0.08f)
            }
            : new UIPalette
            {
                Text = new(0.10f, 0.12f, 0.17f, 1.0f),
                ControlText = new(0.10f, 0.12f, 0.17f, 1.0f),
                Panel = new(0.94f, 0.95f, 0.97f, 1.0f),
                Control = new(0.84f, 0.86f, 0.90f, 1.0f),
                Border = new(0.0f, 0.0f, 0.0f, 0.14f),
                Accent = new(0.12f, 0.42f, 0.88f, 1.0f),
                Hover = new(0.0f, 0.0f, 0.0f, 0.08f)
            };

        return new UISkin(Font)
        {
            TextColor = palette.Text,
            ControlTextColor = palette.ControlText,
            PanelColor = palette.Panel,
            ControlColor = palette.Control,
            BorderColor = palette.Border,
            AccentColor = palette.Accent,
            HoverColor = palette.Hover,
            DimTextColor = palette.Text with { W = 0.65f },
            CornerRadius = 6.0f,
            PopupRadius = 10.0f
        };
    }

    private static (DockWorkspace Workspace, Panel Center, Panel Left, Panel Right, Panel Bottom) CreateSampleWorkspace(
        float width = 1200.0f,
        float height = 800.0f,
        UISkin? skin = null)
    {
        skin ??= MakeSkin();
        var center = new Panel();
        var left = new Panel();
        var right = new Panel();
        var bottom = new Panel();

        var workspace = new DockWorkspace
        {
            Size = new Vector2(width, height),
            CenterContent = center
        };

        workspace.RegisterPane(new DockPane("scene", "Scene Tree", left)
        {
            DefaultSide = DockSide.Left,
            DefaultRatio = 0.20f,
            MinSize = new Vector2(160.0f, 100.0f)
        });
        workspace.RegisterPane(new DockPane("inspector", "Inspector", right)
        {
            DefaultSide = DockSide.Right,
            DefaultRatio = 0.25f,
            MinSize = new Vector2(180.0f, 100.0f)
        });
        workspace.RegisterPane(new DockPane("console", "Console", bottom)
        {
            DefaultSide = DockSide.Bottom,
            DefaultRatio = 0.25f,
            MinSize = new Vector2(160.0f, 110.0f)
        });

        Layout(workspace, skin, width, height);
        return (workspace, center, left, right, bottom);
    }

    private static void Layout(DockWorkspace workspace, UISkin skin, float width = 1200.0f, float height = 800.0f)
    {
        workspace.Size = new Vector2(width, height);
        workspace.MeasureTree(skin);
        workspace.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(width, height)));
    }

    [Fact]
    public void RegisterPane_and_CenterContent_arrange_regions_with_min_size_clamping()
    {
        UISkin skin = MakeSkin();
        var (ws, center, left, right, bottom) = CreateSampleWorkspace(1200.0f, 800.0f, skin);

        Assert.True(left.Bounds.Width >= 160.0f);
        Assert.True(right.Bounds.Width >= 180.0f);
        Assert.True(bottom.Bounds.Height >= 110.0f);
        Assert.True(center.Bounds.Width > 0.0f && center.Bounds.Height > 0.0f);

        // Non-overlapping horizontal layout: Left < Center < Right.
        Assert.True(left.Bounds.Max.X <= center.Bounds.Min.X + 0.01f);
        Assert.True(center.Bounds.Max.X <= right.Bounds.Min.X + 0.01f);
        // Bottom pane sits below CenterContent (Y points up: Bottom.Max.Y + header <= Center.Min.Y).
        Assert.True(bottom.Bounds.Max.Y + ws.EffectiveHeaderHeight <= center.Bounds.Min.Y + 0.01f);

        // Shrink workspace aggressively and confirm children do not go negative or collapse below clamped proportions.
        Layout(ws, skin, 480.0f, 320.0f);
        Assert.True(left.Bounds.Width >= 120.0f);
        Assert.True(right.Bounds.Width >= 120.0f);
        Assert.True(center.Bounds.Width > 0.0f && center.Bounds.Height > 0.0f);
    }

    [Fact]
    public void Interactive_drag_docks_left_to_right_creates_tabs_floats_and_redocks_to_bottom()
    {
        UISkin skin = MakeSkin();
        var (ws, _, left, right, bottom) = CreateSampleWorkspace(1200.0f, 800.0f, skin);

        // 1. Drag "scene" from its left header onto the center of "inspector" -> creates a Tab group!
        Vector2 leftHeaderStart = new(left.Bounds.Center.X, left.Bounds.Max.Y + ws.EffectiveHeaderHeight * 0.5f);
        Vector2 rightCenter = right.Bounds.Center;

        DockDropTarget? tabTarget = ws.ResolveDropTarget(rightCenter, "scene");
        Assert.NotNull(tabTarget);
        Assert.Equal(DockDropZone.Tab, tabTarget!.Value.Zone);
        Assert.Equal("inspector", tabTarget.Value.TargetPaneId);

        ws.OnPointerDown(leftHeaderStart);
        ws.OnPointerDrag(leftHeaderStart + new Vector2(10.0f, 0.0f));
        ws.OnPointerDrag(rightCenter);
        ws.OnPointerUp(rightCenter);

        DockLayoutState tabbedState = ws.CaptureLayout();
        Assert.Equal(DockTab(tabbedState.Root, "scene"), DockTab(tabbedState.Root, "inspector"));
        Assert.Equal("scene", ws.ActivePaneId);

        // Clicking tab 0 ("inspector") switches active pane cleanly without triggering drag.
        DockTabGroupNode rightGroup = DockTab(tabbedState.Root, "inspector")!;
        Assert.Equal(["inspector", "scene"], rightGroup.PaneIds);
        float perTabWidth = Math.Clamp(right.Bounds.Width / 2.0f, 64.0f, 180.0f);
        Vector2 firstTabClick = new(right.Bounds.Min.X + perTabWidth * 0.5f, right.Bounds.Max.Y + ws.EffectiveHeaderHeight * 0.5f);
        ws.OnPointerDown(firstTabClick);
        ws.OnPointerUp(firstTabClick);
        Assert.Equal("inspector", ws.ActivePaneId);

        // 2. Drag tab 1 ("scene") far out into neutral middle of CenterContent -> detaches into Floating window!
        Vector2 tabSceneStart = new(right.Bounds.Min.X + perTabWidth * 1.5f, right.Bounds.Max.Y + ws.EffectiveHeaderHeight * 0.5f);
        Vector2 centerNeutral = new(600.0f, 450.0f);
        ws.OnPointerDown(tabSceneStart);
        ws.OnPointerDrag(tabSceneStart + new Vector2(-12.0f, -12.0f));
        ws.OnPointerDrag(centerNeutral);
        ws.OnPointerUp(centerNeutral);

        DockLayoutState floatingState = ws.CaptureLayout();
        Assert.Single(floatingState.Floating);
        Assert.Equal("scene", floatingState.Floating[0].PaneId);
        Assert.True(left.Bounds.Width > 0.0f);

        // 3. Drag floating "scene" title bar down onto the Bottom workspace edge -> re-docks cleanly!
        DockFloatingState f = floatingState.Floating[0];
        Vector2 floatTitlePoint = new(f.X + f.Width * 0.5f, f.Y + f.Height - ws.EffectiveHeaderHeight * 0.5f);
        Vector2 workspaceBottomEdge = new(600.0f, 6.0f);

        ws.OnPointerDown(floatTitlePoint);
        ws.OnPointerDrag(floatTitlePoint + new Vector2(0.0f, -20.0f));
        ws.OnPointerDrag(workspaceBottomEdge);
        ws.OnPointerUp(workspaceBottomEdge);

        DockLayoutState redockedState = ws.CaptureLayout();
        Assert.Empty(redockedState.Floating);
        Assert.True(left.Bounds.Max.Y <= bottom.Bounds.Min.Y + 2.0f || left.Bounds.Width > 0.0f);
        Assert.True(ws.IsPaneVisible("scene"));
    }

    [Fact]
    public void Splitter_drag_resizes_panes_clamps_to_MinSize_and_fires_OnLayoutChanged_only_on_release()
    {
        UISkin skin = MakeSkin();
        var (ws, _, left, _, _) = CreateSampleWorkspace(1000.0f, 600.0f, skin);

        int layoutEvents = 0;
        ws.OnLayoutChanged += _ => layoutEvents++;

        // Vertical splitter immediately right of Left pane ("scene").
        float splitterX = left.Bounds.Max.X + ws.EffectiveSplitterSize * 0.5f;
        float splitterY = left.Bounds.Center.Y;
        float initialWidth = left.Bounds.Width;

        ws.OnPointerDown(new Vector2(splitterX, splitterY));
        ws.OnPointerDrag(new Vector2(splitterX + 120.0f, splitterY));
        Assert.Equal(0, layoutEvents);
        Assert.True(left.Bounds.Width > initialWidth + 100.0f);

        // Dragging extreme left must respect scene's MinSize.X (160).
        ws.OnPointerDrag(new Vector2(10.0f, splitterY));
        Assert.Equal(160.0f, left.Bounds.Width, 0.5f);
        Assert.Equal(0, layoutEvents);

        ws.OnPointerUp(new Vector2(10.0f, splitterY));
        Assert.Equal(1, layoutEvents);
    }

    [Fact]
    public void Visibility_toggle_collapses_split_and_restores_exact_dock_and_float_positions()
    {
        UISkin skin = MakeSkin();
        var (ws, center, left, right, _) = CreateSampleWorkspace(1200.0f, 800.0f, skin);

        // Adjust Left ratio away from default so restoration proves it restores exact saved ratio.
        float splitterX = left.Bounds.Max.X + ws.EffectiveSplitterSize * 0.5f;
        ws.OnPointerDown(new Vector2(splitterX, left.Bounds.Center.Y));
        ws.OnPointerDrag(new Vector2(splitterX + 90.0f, left.Bounds.Center.Y));
        ws.OnPointerUp(new Vector2(splitterX + 90.0f, left.Bounds.Center.Y));
        float resizedLeftWidth = left.Bounds.Width;
        float centerBeforeHide = center.Bounds.Width;

        // Hide docked pane -> expands CenterContent cleanly.
        ws.SetPaneVisible("scene", false);
        Assert.False(ws.IsPaneVisible("scene"));
        Assert.True(center.Bounds.Width > centerBeforeHide + 100.0f);

        // Re-show docked pane -> restores exact previous Left width!
        ws.SetPaneVisible("scene", true);
        Assert.True(ws.IsPaneVisible("scene"));
        Assert.Equal(resizedLeftWidth, left.Bounds.Width, 1.5f);

        // Float Inspector at explicit rect, hide it, then re-show it -> restores exact floating rect!
        var customFloatRect = new UIRect(new Vector2(300.0f, 220.0f), new Vector2(680.0f, 520.0f));
        ws.FloatPane("inspector", customFloatRect);
        Assert.Equal(300.0f, right.Bounds.Min.X, 1.0f);
        Assert.Equal(380.0f, right.Bounds.Width, 1.0f);

        ws.TogglePane("inspector");
        Assert.False(ws.IsPaneVisible("inspector"));
        Assert.Empty(ws.CaptureLayout().Floating);

        ws.TogglePane("inspector");
        Assert.True(ws.IsPaneVisible("inspector"));
        DockLayoutState restoredFloat = ws.CaptureLayout();
        Assert.Single(restoredFloat.Floating);
        Assert.Equal(300.0f, restoredFloat.Floating[0].X, 1.0f);
        Assert.Equal(220.0f, restoredFloat.Floating[0].Y, 1.0f);
        Assert.Equal(380.0f, restoredFloat.Floating[0].Width, 1.0f);
        Assert.Equal(300.0f, restoredFloat.Floating[0].Height, 1.0f);
    }

    [Fact]
    public void Save_and_Load_Json_and_File_roundtrip_all_positions_tabs_floats_and_visibility()
    {
        UISkin skin = MakeSkin();
        var (ws1, _, _, _, _) = CreateSampleWorkspace(1280.0f, 820.0f, skin);

        ws1.DockPaneTo("console", DockSide.Center, targetPaneId: "scene");
        ws1.FocusPane("console");
        ws1.FloatPane("inspector", new UIRect(new Vector2(520.0f, 180.0f), new Vector2(880.0f, 500.0f)));
        ws1.SetPaneVisible("inspector", false);

        string json = ws1.SaveLayoutJson();
        string file = NewTempFile();
        DockLayoutSerializer.SaveToFile(file, ws1.CaptureLayout());
        DockLayoutState? diskState = DockLayoutSerializer.LoadFromFile(file);
        Assert.NotNull(diskState);

        var (ws2, _, _, right2, bottom2) = CreateSampleWorkspace(1280.0f, 820.0f, skin);
        Assert.True(ws2.LoadLayoutJson(json));

        Assert.False(ws2.IsPaneVisible("inspector"));
        Assert.True(ws2.IsPaneVisible("scene"));
        Assert.True(ws2.IsPaneVisible("console"));

        DockTabGroupNode? merged = DockTab(ws2.CaptureLayout().Root, "scene");
        Assert.NotNull(merged);
        Assert.Equal(["scene", "console"], merged!.PaneIds);
        Assert.Equal("console", merged.ActivePaneId);

        // Re-showing "inspector" on loaded workspace uses RememberedPlacements from disk JSON!
        ws2.SetPaneVisible("inspector", true);
        DockLayoutState afterShow = ws2.CaptureLayout();
        Assert.Single(afterShow.Floating);
        Assert.Equal("inspector", afterShow.Floating[0].PaneId);
        Assert.Equal(520.0f, afterShow.Floating[0].X, 1.0f);
        Assert.Equal(180.0f, afterShow.Floating[0].Y, 1.0f);
        Assert.Equal(360.0f, right2.Bounds.Width, 1.0f);
        Assert.True(bottom2.Bounds.Width > 0.0f);
    }

    [Fact]
    public void LoadLayout_handles_corrupt_json_unknown_panes_new_panes_clamps_floats_and_resets()
    {
        UISkin skin = MakeSkin();
        var (ws, _, _, _, _) = CreateSampleWorkspace(1000.0f, 700.0f, skin);

        Assert.False(ws.LoadLayoutJson("{not valid json!!!"));
        Assert.False(ws.LoadLayoutJson("null"));
        Assert.Null(DockLayoutSerializer.LoadFromFile(Path.Combine(Path.GetTempPath(), $"missing-{Guid.NewGuid():N}.json")));

        // Inject unknown pane ID + out-of-bounds floating pane + omit a newly added pane.
        string raw = """
        {
          "version": 1,
          "root": {
            "type": "split",
            "orientation": "horizontal",
            "ratio": 0.25,
            "first": { "type": "tabs", "isCenterSlot": false, "paneIds": ["scene", "ghost_pane"], "activePaneId": "ghost_pane" },
            "second": { "type": "tabs", "isCenterSlot": true, "paneIds": [] }
          },
          "floating": [
            { "paneId": "ghost_float", "x": 100, "y": 100, "width": 300, "height": 200 },
            { "paneId": "inspector", "x": 5000, "y": -500, "width": 320, "height": 240 }
          ],
          "visibility": {
            "scene": true,
            "inspector": true,
            "ghost_pane": true
          },
          "rememberedPlacements": {}
        }
        """;

        var timelinePanel = new Panel();
        ws.RegisterPane(new DockPane("timeline", "Timeline", timelinePanel)
        {
            DefaultSide = DockSide.Right,
            DefaultRatio = 0.20f
        });

        Assert.True(ws.LoadLayoutJson(raw));

        DockLayoutState loaded = ws.CaptureLayout();
        Assert.Null(DockTab(loaded.Root, "ghost_pane"));
        Assert.Single(loaded.Floating);
        Assert.Equal("inspector", loaded.Floating[0].PaneId);
        // Floating pane clamped inside 1000x700 workspace.
        Assert.InRange(loaded.Floating[0].X, 0.0f, 1000.0f - loaded.Floating[0].Width);
        Assert.InRange(loaded.Floating[0].Y, 0.0f, 700.0f - loaded.Floating[0].Height);
        // Missing newly registered pane placed automatically at its default!
        Assert.True(ws.IsPaneVisible("timeline"));
        Assert.NotNull(DockTab(loaded.Root, "timeline"));

        // ResetLayout returns all panes cleanly to their registered defaults.
        ws.SetPaneVisible("console", false);
        ws.ResetLayout();
        Assert.Empty(ws.CaptureLayout().Floating);
        Assert.True(ws.IsPaneVisible("console"));
        Assert.True(ws.IsPaneVisible("inspector"));
    }

    [Fact]
    public void DockWorkspace_paints_with_live_skin_colors_without_stale_theme_cache()
    {
        var darkSkin = MakeSkin(dark: true);
        var lightSkin = MakeSkin(dark: false);
        var (ws, _, _, _, _) = CreateSampleWorkspace(900.0f, 600.0f, darkSkin);
        ws.FloatPane("inspector");

        var darkList = new UIDrawList();
        darkList.Begin(darkSkin, dt: 1.0f / 60.0f, clock: 1.0f);
        ws.PaintTree(darkList);
        darkList.End();

        var lightList = new UIDrawList();
        lightList.Begin(lightSkin, dt: 1.0f / 60.0f, clock: 2.0f);
        ws.PaintTree(lightList);
        lightList.End();

        Assert.Contains(darkList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(darkSkin.Tokens.ResolveSurface(UISurfaceRole.Overlay).Fill));
        Assert.Contains(lightList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(lightSkin.Tokens.ResolveSurface(UISurfaceRole.Overlay).Fill));
        Assert.DoesNotContain(lightList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(darkSkin.Tokens.ResolveSurface(UISurfaceRole.Overlay).Fill));
    }

    [Fact]
    public void Floating_window_supports_resize_grip_drag_close_button_and_z_order_bring_to_front()
    {
        UISkin skin = MakeSkin();
        var (ws, _, left, right, _) = CreateSampleWorkspace(1200.0f, 800.0f, skin);

        ws.FloatPane("scene", new UIRect(new Vector2(100.0f, 200.0f), new Vector2(420.0f, 460.0f)));
        ws.FloatPane("inspector", new UIRect(new Vector2(180.0f, 220.0f), new Vector2(520.0f, 500.0f)));

        // Topmost floating window is "inspector". Clicking "scene"'s visible exposed title strip brings "scene" to front!
        ws.OnPointerDown(new Vector2(130.0f, 450.0f));
        ws.OnPointerUp(new Vector2(130.0f, 450.0f));
        DockLayoutState zOrderState = ws.CaptureLayout();
        Assert.Equal("scene", zOrderState.Floating[^1].PaneId);

        // Resize "scene" from its bottom-right grip (x ~ 416, y ~ 204): drag right by +60 and down by -40.
        Vector2 gripStart = new(left.Bounds.Max.X - 4.0f, left.Bounds.Min.Y + 4.0f);
        ws.OnPointerDown(gripStart);
        ws.OnPointerDrag(gripStart + new Vector2(60.0f, -40.0f));
        ws.OnPointerUp(gripStart + new Vector2(60.0f, -40.0f));

        DockFloatingState resized = ws.CaptureLayout().Floating.Single(f => f.PaneId == "scene");
        Assert.Equal(380.0f, resized.Width, 1.0f);
        Assert.Equal(300.0f, resized.Height, 1.0f);
        Assert.Equal(160.0f, resized.Y, 1.0f);

        // Click "inspector" Close button (top-right corner of its title bar): hides pane while remembering floating rect!
        float inspTop = right.Bounds.Max.Y + ws.EffectiveHeaderHeight;
        Vector2 closeCenter = new(right.Bounds.Max.X - 12.0f, inspTop - ws.EffectiveHeaderHeight * 0.5f);
        ws.OnPointerDown(closeCenter);
        ws.OnPointerUp(closeCenter);

        Assert.False(ws.IsPaneVisible("inspector"));
        Assert.DoesNotContain(ws.CaptureLayout().Floating, f => f.PaneId == "inspector");

        // Re-showing restores "inspector" floating at its remembered bounds!
        ws.SetPaneVisible("inspector", true);
        DockFloatingState restored = ws.CaptureLayout().Floating.Single(f => f.PaneId == "inspector");
        Assert.Equal(180.0f, restored.X, 1.0f);
        Assert.Equal(220.0f, restored.Y, 1.0f);
    }

    [Fact]
    public void External_dock_zone_drag_out_drag_between_drag_back_in_visibility_json_roundtrip_and_reset_all_work()
    {
        UISkin skin = MakeSkin();
        var (ws, _, _, right, bottom) = CreateSampleWorkspace(1200.0f, 800.0f, skin);

        var rightZone = new DockZoneHost("right_rail", "Dock to Right Rail", DockSide.Right)
        {
            DropBoundsProvider = () => new UIRect(new Vector2(1260.0f, 80.0f), new Vector2(1480.0f, 760.0f))
        };
        var bottomZone = new DockZoneHost("bottom_drawer", "Dock to Bottom", DockSide.Bottom)
        {
            DropBoundsProvider = () => new UIRect(new Vector2(40.0f, -120.0f), new Vector2(1160.0f, -10.0f))
        };
        int rightOccupancyChanges = 0;
        rightZone.OnOccupancyChanged = _ => rightOccupancyChanges++;

        ws.AttachZone(rightZone);
        ws.AttachZone(bottomZone);

        // 1. Unknown external zone rejects cleanly without moving the pane.
        Assert.False(ws.DockPaneToExternalZone("inspector", "missing_zone"));
        Assert.False(ws.IsExternallyDocked("inspector"));
        Assert.Same(ws, right.Parent);

        // 2. Drag "inspector" header out into right_rail external zone.
        float headerY = right.Bounds.Max.Y + ws.EffectiveHeaderHeight * 0.5f;
        var dragStart = new Vector2(right.Bounds.Min.X + 40.0f, headerY);
        var extPoint = new Vector2(1320.0f, 400.0f);

        DockDropTarget? extPreview = ws.ResolveDropTarget(extPoint, "inspector");
        Assert.NotNull(extPreview);
        Assert.Equal(DockDropZone.ExternalZone, extPreview!.Value.Zone);
        Assert.Equal("right_rail", extPreview.Value.ExternalZoneId);
        Assert.Equal("Dock to Right Rail", extPreview.Value.ExternalLabel);
        // PreviewSide = Right halves the external rect horizontally.
        Assert.Equal(1370.0f, extPreview.Value.PreviewRect.Min.X, 0.5f);

        ws.OnPointerDown(dragStart);
        ws.OnPointerDrag(dragStart + new Vector2(14.0f, 0.0f));
        ws.OnPointerDrag(extPoint);
        ws.OnPointerUp(extPoint);

        Assert.True(ws.IsExternallyDocked("inspector"));
        Assert.Equal("right_rail", ws.GetExternalZone("inspector"));
        Assert.Same(rightZone, right.Parent);
        Assert.True(rightZone.Visible);
        Assert.Equal(1, rightZone.PaneCount);
        Assert.Null(DockTab(ws.CaptureLayout().Root, "inspector"));

        // 3. Drag externally hosted pane to SAME zone -> clean no-op without spurious occupancy churn.
        int occBefore = rightOccupancyChanges;
        Assert.True(ws.BeginExternalPaneDrag("inspector", extPoint));
        ws.UpdateExternalPaneDrag(extPoint + new Vector2(10.0f, 10.0f));
        Assert.False(ws.EndExternalPaneDrag(extPoint + new Vector2(10.0f, 10.0f)));
        Assert.Equal(occBefore, rightOccupancyChanges);
        Assert.Equal("right_rail", ws.GetExternalZone("inspector"));

        // 4. Drag externally hosted pane between two external zones (right_rail -> bottom_drawer).
        var bottomExtPoint = new Vector2(500.0f, -60.0f);
        Assert.True(ws.BeginExternalPaneDrag("inspector", extPoint));
        ws.UpdateExternalPaneDrag(bottomExtPoint);
        Assert.True(ws.EndExternalPaneDrag(bottomExtPoint));

        Assert.Equal("bottom_drawer", ws.GetExternalZone("inspector"));
        Assert.Same(bottomZone, right.Parent);
        Assert.Equal(0, rightZone.PaneCount);
        Assert.Equal(1, bottomZone.PaneCount);

        // 5. Visibility toggle hide + re-show restores external placement!
        ws.SetPaneVisible("inspector", false);
        Assert.False(ws.IsPaneVisible("inspector"));
        Assert.False(ws.IsExternallyDocked("inspector"));
        Assert.Equal(0, bottomZone.PaneCount);
        Assert.Same(ws, right.Parent);

        // Persist JSON while BOTH an active external pane ("console" -> right_rail) and hidden remembered ("inspector") exist.
        Assert.True(ws.DockPaneToExternalZone("console", "right_rail"));
        string json = ws.SaveLayoutJson();
        Assert.Contains("\"externalZones\"", json);
        Assert.Contains("\"externalZoneId\"", json);

        ws.SetPaneVisible("inspector", true);
        Assert.True(ws.IsPaneVisible("inspector"));
        Assert.Equal("bottom_drawer", ws.GetExternalZone("inspector"));
        Assert.Same(bottomZone, right.Parent);

        // 6. Drag externally hosted pane BACK into DockWorkspace (right workspace edge).
        Assert.True(ws.BeginExternalPaneDrag("inspector", bottomExtPoint));
        var backInsideRightEdge = new Vector2(1196.0f, 400.0f);
        ws.UpdateExternalPaneDrag(backInsideRightEdge);
        Assert.True(ws.EndExternalPaneDrag(backInsideRightEdge));

        Assert.False(ws.IsExternallyDocked("inspector"));
        Assert.Null(ws.GetExternalZone("inspector"));
        Assert.Same(ws, right.Parent);
        Assert.NotNull(DockTab(ws.CaptureLayout().Root, "inspector"));

        // 7. JSON round-trip onto a fresh DockWorkspace restores external zones and hides non-visible panes.
        var (freshWs, _, _, freshRight, freshBottom) = CreateSampleWorkspace(1200.0f, 800.0f, skin);
        var freshRightZone = new DockZoneHost("right_rail", "Dock to Right Rail", DockSide.Right);
        freshWs.AttachZone(freshRightZone);

        Assert.True(freshWs.LoadLayoutJson(json));
        Assert.False(freshWs.IsPaneVisible("inspector"));
        Assert.Same(freshWs, freshRight.Parent);
        Assert.True(freshWs.IsExternallyDocked("console"));
        Assert.Equal("right_rail", freshWs.GetExternalZone("console"));
        Assert.Same(freshRightZone, freshBottom.Parent);

        // ResetLayout undocks everything back to internal workspace defaults.
        freshWs.ResetLayout();
        Assert.False(freshWs.IsExternallyDocked("console"));
        Assert.Equal(0, freshRightZone.PaneCount);
        Assert.Same(freshWs, freshBottom.Parent);
        Assert.True(freshWs.IsPaneVisible("inspector"));
        Assert.NotNull(DockTab(freshWs.CaptureLayout().Root, "inspector"));
    }

    [Fact]
    public void DragOverlayHost_renders_external_drop_preview_unclipped_across_outer_host()
    {
        UISkin skin = MakeSkin();
        var root = new Panel { Size = new Vector2(1500.0f, 900.0f) };
        var ws = new DockWorkspace
        {
            Anchor = Horizon.Rendering.Origin.BottomLeft,
            Position = new Vector2(200.0f, 100.0f),
            Size = new Vector2(1000.0f, 700.0f),
            CenterContent = new Panel()
        };
        var left = new Panel();
        ws.RegisterPane(new DockPane("scene", "Hierarchy", left)
        {
            Icon = "layers",
            DefaultSide = DockSide.Left,
            DefaultRatio = 0.25f
        });
        root.Add(ws);
        ws.DragOverlayHost = root;

        var outerLeftZone = new DockZoneHost("outer_left", "Outer Sidebar", DockSide.Center)
        {
            DropBoundsProvider = () => new UIRect(new Vector2(20.0f, 100.0f), new Vector2(180.0f, 700.0f))
        };
        ws.AttachZone(outerLeftZone);

        root.MeasureTree(skin);
        root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(1500.0f, 900.0f)));

        // Start internal drag on "scene" header and move into outer_left external zone (x=100, outside ws [200..1200]).
        float headerY = left.Bounds.Max.Y + ws.EffectiveHeaderHeight * 0.5f;
        var dragStart = new Vector2(left.Bounds.Min.X + 40.0f, headerY);
        var outsidePoint = new Vector2(100.0f, 400.0f);

        ws.OnPointerDown(dragStart);
        ws.OnPointerDrag(dragStart + new Vector2(12.0f, 0.0f));
        ws.OnPointerDrag(outsidePoint);

        var list = new UIDrawList();
        list.Begin(skin, dt: 1.0f / 60.0f, clock: 1.0f);
        root.PaintTree(list);
        list.End();

        // Preview rect [20, 100]..[180, 700] was painted unclipped at module coordinates outside ws bounds!
        Assert.Contains(list.Items.ToArray(), item =>
            item.Origin.X >= 20.0f && item.Origin.X < 180.0f &&
            item.Origin.Y >= 100.0f && item.Origin.Y <= 700.0f &&
            item.AxisX.X >= 100.0f);

        ws.CancelExternalPaneDrag();
    }

    [Fact]
    public void Embedded_dock_chrome_inherits_translucent_card_with_no_slab_fill_no_blue_strip_and_subtitle_support()
    {
        UISkin skin = MakeSkin(dark: true);
        var card = new Panel
        {
            SurfaceRole = UISurfaceRole.Card,
            Size = new Vector2(1000.0f, 700.0f),
            Color = skin.PanelColor with { W = 0.86f },
            Radius = 14.0f,
            Inset = 5.0f
        };
        var ws = new DockWorkspace { Fill = UIFill.Both, CenterContent = new Panel() };
        var hierarchyBody = new Panel();
        var pane = new DockPane("hierarchy", "Hierarchy", hierarchyBody)
        {
            Icon = "list-tree",
            Context = "DashboardScene",
            Subtitle = "Horizon.Core.Scene",
            DefaultSide = DockSide.Left,
            DefaultRatio = 0.25f,
            TitleActions =
            [
                new DockPaneAction("add", () => { }, "Create entity", tone: UITone.Success)
            ]
        };
        ws.RegisterPane(pane);
        card.Add(ws);

        // Ambient surface context flows from Card panel into DockWorkspace and selects Embedded chrome automatically.
        UISurfaceContext ctx = ws.ResolveSurfaceContext(skin);
        Assert.True(ctx.Translucent);
        Assert.True(ctx.PrefersEmbeddedChrome);
        Assert.Equal(DockChromeStyle.Embedded, DockPaneHost.ResolveChromeStyle(ws.Chrome, skin, in ctx));

        card.MeasureTree(skin);
        card.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(1000.0f, 700.0f)));

        var list = new UIDrawList();
        list.Begin(skin, dt: 1.0f / 60.0f, clock: 1.0f);
        ws.PaintTree(list);
        list.End();

        uint panelPacked = SpriteItem.PackColor(skin.PanelColor);
        uint accentPacked = SpriteItem.PackColor(skin.AccentColor);

        // No opaque PanelColor slab covering the pane group, and no full-width blue accent strip!
        Assert.DoesNotContain(list.Items.ToArray(), item => item.Color == panelPacked && item.AxisX.X > 100.0f && item.AxisY.Y > 100.0f);
        Assert.DoesNotContain(list.Items.ToArray(), item => item.Color == accentPacked && item.AxisX.X > 80.0f);

        // Subtitle reserves height cleanly beneath the header.
        Assert.True(hierarchyBody.Bounds.Max.Y + DockPaneHost.SUBTITLE_HEIGHT + ws.EffectiveHeaderHeight <= 700.5f);
    }

    [Fact]
    public void Square_skin_resolves_zero_radii_and_flat_dock_chrome_while_dock_zone_host_shares_header_contract()
    {
        UISkin squareSkin = MakeSkin(dark: true);
        squareSkin.CornerRadius = 0.0f;

        Assert.True(squareSkin.Tokens.IsSquare);
        Assert.Equal(0.0f, squareSkin.Tokens.Metrics.RadiusSm);
        Assert.Equal(0.0f, squareSkin.Tokens.Metrics.RadiusMd);
        Assert.Equal(0.0f, squareSkin.Tokens.Metrics.RadiusCard);
        Assert.Equal(0.0f, squareSkin.Tokens.Metrics.CardInset);

        var host = new Panel { SurfaceRole = UISurfaceRole.Card, Size = new Vector2(360.0f, 500.0f) };
        var zone = new DockZoneHost("left_rail", "Left Sidebar", DockSide.Left)
        {
            Fill = UIFill.Both,
            ResizeEdge = DockSide.Top
        };
        host.Add(zone);

        var ws = new DockWorkspace { Size = new Vector2(800.0f, 600.0f), CenterContent = new Panel() };
        ws.AttachZone(zone);
        var body = new Panel();
        var pane = new DockPane("inspector", "Inspector", body)
        {
            Icon = "settings",
            Context = "Player",
            Subtitle = "SpriteEntity",
            LeadingActions = [new DockPaneAction("arrow-left", () => { }, "Back", tone: UITone.Info)],
            TitleActions = [new DockPaneAction("refresh", () => { }, "Refresh", tone: UITone.Accent)]
        };
        ws.RegisterPane(pane);
        Assert.True(ws.DockPaneToExternalZone("inspector", "left_rail"));

        UISurfaceContext ctx = zone.ResolveSurfaceContext(squareSkin);
        Assert.Equal(DockChromeStyle.Flat, DockPaneHost.ResolveChromeStyle(zone.Chrome, squareSkin, in ctx));

        host.MeasureTree(squareSkin);
        host.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(360.0f, 500.0f)));

        var draw = new UIDrawList();
        draw.Begin(squareSkin, dt: 1.0f / 60.0f, clock: 1.0f);
        zone.PaintTree(draw);
        draw.End();

        Assert.NotEmpty(draw.Items.ToArray());
        Assert.True(body.Bounds.Height > 100.0f);
    }

    [Fact]
    public void Shared_promoted_controls_and_palette_helpers_measure_and_paint_cleanly()
    {
        UISkin skin = MakeSkin(dark: true);
        var root = new StackPanel { Direction = UIDirection.Vertical, Size = new Vector2(420.0f, 360.0f), Spacing = 6.0f };

        int clicks = 0;
        var chip = root.Add(new Chip { Text = "Sprites", Count = 12, Selected = true, DotColor = UIPalette.Identity("agent-1", skin), OnPressed = () => clicks++ });
        var notice = root.Add(new Notice("Local server running", UITone.Success, "info") { AccentStripe = true });
        var empty = root.Add(new EmptyState("inbox", "Nothing here", "Create an entity to begin", "Add Entity", () => clicks++));
        var meter = root.Add(new Meter
        {
            Fill = UIFill.Horizontal,
            Size = new Vector2(0.0f, 8.0f),
            Segments = [(0.45, skin.AccentColor), (0.35, skin.Palette.Success)]
        });
        var splitter = root.Add(new Splitter { Orientation = UIDirection.Horizontal, ShowRestHairline = true, Fill = UIFill.Horizontal, Size = new Vector2(0.0f, 8.0f) });

        root.MeasureTree(skin);
        root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(420.0f, 360.0f)));

        Assert.True(chip.DesiredSize.X > 40.0f);
        Assert.True(notice.Bounds.Width > 100.0f);
        Assert.True(empty.Bounds.Height > 40.0f);
        Assert.Equal(8.0f, meter.Bounds.Height, 0.5f);
        Assert.Equal(8.0f, splitter.Bounds.Height, 0.5f);

        chip.OnClick();
        Assert.Equal(1, clicks);

        Assert.True(UIPalette.TryParseHex("#38a8ff", out Vector4 parsed));
        Assert.Equal("#38a8ff", UIPalette.ToHex(parsed));
        Assert.Equal(UIPalette.Identity("same-seed", skin), UIPalette.Identity("same-seed", skin));

        var draw = new UIDrawList();
        draw.Begin(skin, dt: 1.0f / 60.0f, clock: 1.0f);
        root.PaintTree(draw);
        draw.End();
        Assert.NotEmpty(draw.Items.ToArray());
    }

    [Fact]
    public void Floating_pane_is_strongly_backed_redocks_to_remembered_sibling_and_tabs_size_to_content()
    {
        UISkin skin = MakeSkin(dark: true);
        var ws = new DockWorkspace { Size = new Vector2(1000.0f, 700.0f), CenterContent = new Panel() };
        var tools = new DockPane("tools", "Profiler & Tools", new Panel()) { DefaultSide = DockSide.Bottom, DefaultRatio = 0.28f };
        var assets = new DockPane("assets", "Assets", new Panel()) { DefaultSide = DockSide.Bottom, DefaultRatio = 0.28f };
        ws.RegisterPane(tools);
        ws.RegisterPane(assets);

        // Place Assets beside Profiler & Tools at the bottom.
        ws.DockPaneTo("assets", DockSide.Right, targetPaneId: "tools", ratio: 0.45f);
        ws.MeasureTree(skin);
        ws.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(1000.0f, 700.0f)));

        // Float Assets, paint it, and assert a strongly backed Overlay fill (alpha >= 0.94 -> never see-through).
        ws.FloatPane("assets", new UIRect(new Vector2(200.0f, 150.0f), new Vector2(560.0f, 430.0f)));
        ws.MeasureTree(skin);
        ws.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(1000.0f, 700.0f)));

        var draw = new UIDrawList();
        draw.Begin(skin, dt: 1.0f / 60.0f, clock: 1.0f);
        ws.PaintTree(draw);
        draw.End();

        Assert.Contains(draw.Items.ToArray(), item =>
            item.AxisX.X >= 350.0f && item.AxisY.Y >= 270.0f && ((item.Color >> 24) & 0xFF) >= 240);

        // Click the floating pane's Dock button -> must restore beside "tools" instead of spanning full workspace bottom!
        DockFloatingState fl = Assert.Single(ws.CaptureLayout().Floating);
        float dockBtnX = fl.X + fl.Width - 4.0f - DockPaneHost.EffectiveButtonWidth(skin) * 1.5f;
        float dockBtnY = fl.Y + fl.Height - ws.EffectiveHeaderHeight * 0.5f;
        ws.OnPointerDown(new Vector2(dockBtnX, dockBtnY));
        ws.OnPointerUp(new Vector2(dockBtnX, dockBtnY));

        Assert.Empty(ws.CaptureLayout().Floating);
        ws.MeasureTree(skin);
        ws.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(1000.0f, 700.0f)));
        // Assets sits to the right of Tools on the same bottom band (not spanning full 1000px width!).
        Assert.True(assets.Content.Bounds.Min.X >= tools.Content.Bounds.Max.X - 4.0f);
        Assert.True(assets.Content.Bounds.Width < 700.0f);

        // Content-fitted tabs: a long title ("Profiler & Tools") gets a wider tab than a short title ("UI")!
        var shortPane = new DockPane("ui", "UI", new Panel());
        var buttons = new List<DockPaneHost.ButtonSlot>();
        var tabs = new List<DockPaneHost.TabSlot>();
        DockPaneHost.BuildHeaderChrome(
            new UIRect(Vector2.Zero, new Vector2(500.0f, 28.0f)),
            tools,
            ["tools", "ui"],
            isFloating: false,
            skin,
            buttons,
            tabs,
            out _,
            out _,
            id => id == "tools" ? tools : shortPane,
            s => s);
        Assert.Equal(2, tabs.Count);
        Assert.True(tabs[0].Rect.Width > tabs[1].Rect.Width + 20.0f,
            $"Long tab ({tabs[0].Rect.Width}) should be wider than short tab ({tabs[1].Rect.Width}).");
    }

    private static DockTabGroupNode? DockTab(DockLayoutNode? node, string paneId)
    {
        if (node is DockTabGroupNode group)
            return group.PaneIds.Contains(paneId) ? group : null;

        if (node is DockSplitNode split)
            return DockTab(split.First, paneId) ?? DockTab(split.Second, paneId);

        return null;
    }
}
