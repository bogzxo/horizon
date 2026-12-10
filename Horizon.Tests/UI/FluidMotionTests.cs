using System.Numerics;
using System.Reflection;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

/// <summary>
/// Headless unit tests for Wave 7-A Applesque fluid motion: <see cref="UISpringPreset"/>, <see cref="UIRubberBand"/>,
/// matched-geometry sliding pills (<see cref="TabStrip"/>, <see cref="TabPanel"/>, <see cref="ListBox"/>, <see cref="MenuPanel"/>),
/// <see cref="MenuPanel"/> graceful submenu exit, <see cref="UIDialog"/> / <see cref="UIChooser"/> fluid spring transitions,
/// tactile <see cref="Button"/> press squish, and Xcode-style <see cref="CodeEditor.TriggerMatchPulse"/>.
/// </summary>
[Collection("UI focus restoration")]
public sealed class FluidMotionTests : IDisposable
{
    private const float STEP = 1.0f / 60.0f;

    private readonly bool savedMotion = UIDrawList.Motion;
    private static readonly UISkin FontSkin = new(TestFonts.CascadiaMono);

    private sealed class InspectableTabStrip : TabStrip
    {
        public long Version => PaintVersion;
        public void Draw(UIDrawList list) => Paint(list);
    }

    private sealed class InspectableTabPanel : TabPanel
    {
        public void Draw(UIDrawList list) => Paint(list);
    }

    private sealed class InspectableListBox : ListBox
    {
        public long Version => PaintVersion;
        public void Draw(UIDrawList list) => Paint(list);
    }

    public FluidMotionTests()
    {
        UIDrawList.Motion = true;
    }

    public void Dispose()
    {
        UIDrawList.Motion = savedMotion;
    }

    private static (UICompositor Compositor, UIModule Module, UISkin Skin) MakeHost()
    {
        var skin = new UISkin(FontSkin.Font);
        var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
        typeof(UICompositor).GetField("skin", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(compositor, skin);
        var module = compositor.CreateModule();
        return (compositor, module, skin);
    }

    private static IEnumerable<UIComponent> All(UIComponent component) =>
        component.Children.SelectMany(child => new[] { child }.Concat(All(child)));

    [Fact]
    public void UISpringPreset_profiles_and_pixel_epsilon_settling_behave_as_calibrated()
    {
        // Smooth (dampingRatio = 1.0): zero overshoot from 0 -> 1.
        var smooth = new UISpring(0.0f);
        smooth.SetTarget(1.0f);
        float maxSmooth = 0.0f;
        int smoothSteps = 0;
        while (smooth.Step(STEP, UISpringPreset.Smooth) && smoothSteps < 300)
        {
            maxSmooth = MathF.Max(maxSmooth, smooth.Value);
            smoothSteps++;
        }
        Assert.True(smooth.IsSettled);
        Assert.Equal(1.0f, smooth.Value);
        Assert.True(maxSmooth <= 1.0001f, $"Smooth preset must not overshoot, peaked at {maxSmooth}.");

        // Snappy: crisp, tight settle faster than Smooth.
        var snappy = new UISpring(0.0f);
        snappy.SetTarget(1.0f);
        int snappySteps = 0;
        while (snappy.Step(STEP, UISpringPreset.Snappy) && snappySteps < 300)
            snappySteps++;
        Assert.True(snappy.IsSettled);
        Assert.Equal(1.0f, snappy.Value);
        Assert.True(snappySteps < smoothSteps, $"Snappy ({snappySteps}) should settle faster than Smooth ({smoothSteps}).");

        // Interactive: responds faster in the first frames than Smooth.
        var interactive = new UISpring(0.0f);
        var smoothEarly = new UISpring(0.0f);
        interactive.SetTarget(1.0f);
        smoothEarly.SetTarget(1.0f);
        for (int i = 0; i < 3; i++)
        {
            interactive.Step(STEP, UISpringPreset.Interactive);
            smoothEarly.Step(STEP, UISpringPreset.Smooth);
        }
        Assert.True(interactive.Value > smoothEarly.Value);

        // Bouncy: overshoots past 1.0 and settles back cleanly.
        var bouncy = new UISpring(0.0f);
        bouncy.SetTarget(1.0f);
        float maxBouncy = 0.0f;
        int bouncySteps = 0;
        while (bouncy.Step(STEP, UISpringPreset.Bouncy) && bouncySteps < 300)
        {
            maxBouncy = MathF.Max(maxBouncy, bouncy.Value);
            bouncySteps++;
        }
        Assert.True(bouncy.IsSettled);
        Assert.Equal(1.0f, bouncy.Value);
        Assert.True(maxBouncy > 1.015f, $"Bouncy preset should visibly overshoot 1.0, peaked at {maxBouncy}.");

        // Pixel-scale epsilon settles faster without trailing sub-pixel redraws.
        var defaultEps = new UISpring(0.0f);
        var pixelEps = new UISpring(0.0f);
        defaultEps.SetTarget(200.0f);
        pixelEps.SetTarget(200.0f);
        int defaultSteps = 0, pixelSteps = 0;
        while (defaultEps.Step(STEP, UISpringPreset.Snappy) && defaultSteps < 400)
            defaultSteps++;
        while (pixelEps.Step(STEP, UISpringPreset.Snappy, positionEpsilon: 0.1f) && pixelSteps < 400)
            pixelSteps++;
        Assert.True(pixelEps.IsSettled);
        Assert.Equal(200.0f, pixelEps.Value);
        Assert.True(pixelSteps < defaultSteps, $"Pixel-epsilon spring ({pixelSteps}) should settle before default epsilon ({defaultSteps}).");

        // Direct Value/Target assignment on an uninitialized struct initializes it cleanly.
        var uninit = new UISpring { Value = 10.0f, Target = 20.0f };
        Assert.True(uninit.Initialized);
        Assert.False(uninit.IsSettled);
        Assert.True(uninit.Step(STEP, UISpringPreset.Snappy));
        Assert.InRange(uninit.Value, 10.01f, 20.5f);
    }

    [Fact]
    public void UIRubberBand_Clamp_and_Unclamp_enforce_asymptote_symmetry_and_round_trip()
    {
        Assert.Equal(0.0f, UIRubberBand.Clamp(0.0f, 500.0f));
        Assert.Equal(0.0f, UIRubberBand.Unclamp(0.0f, 500.0f));
        Assert.Equal(0.0f, UIRubberBand.Clamp(float.NaN, 500.0f));
        Assert.Equal(0.0f, UIRubberBand.Unclamp(float.NaN, 500.0f));

        // Asymptotically bounded below extent even for extreme pulls.
        float huge = UIRubberBand.Clamp(250_000.0f, 400.0f);
        Assert.True(huge > 390.0f && huge < 400.0f);

        // Decreasing marginal give (sublinear resistance).
        float d1 = UIRubberBand.Clamp(40.0f, 400.0f);
        float d2 = UIRubberBand.Clamp(80.0f, 400.0f) - d1;
        Assert.True(d1 > d2 && d2 > 0.0f);

        // Odd symmetry and exact round-trip inverse.
        float pos = UIRubberBand.Clamp(120.0f, 400.0f);
        float neg = UIRubberBand.Clamp(-120.0f, 400.0f);
        Assert.Equal(-pos, neg, 4);
        Assert.Equal(120.0f, UIRubberBand.Unclamp(pos, 400.0f), 2);
        Assert.Equal(-120.0f, UIRubberBand.Unclamp(neg, 400.0f), 2);
    }

    [Fact]
    public void TabStrip_sliding_pill_snaps_on_first_paint_glides_on_switch_and_returns_to_static_PaintVersion()
    {
        var (compositor, module, skin) = MakeHost();
        var strip = module.AddComponent(new InspectableTabStrip
        {
            Size = new Vector2(500.0f, 32.0f),
            Selected = 2
        });
        strip.Tabs.Add(new StripTab { Title = "Alpha.cs" });
        strip.Tabs.Add(new StripTab { Title = "BetaDocument.cs" });
        strip.Tabs.Add(new StripTab { Title = "Gamma.cs" });

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(500.0f, 32.0f)));

        // First paint snaps directly to tab 2 (never flies in from 0).
        var draw = new UIDrawList();
        draw.Begin(skin);
        strip.Draw(draw);
        draw.End();

        float tab0X = strip.TabBounds(0).Min.X - strip.Bounds.Min.X;
        float tab2X = strip.TabBounds(2).Min.X - strip.Bounds.Min.X;
        Assert.True(tab2X > 50.0f);
        Assert.Equal(tab2X, strip.ActivePillX, 2);
        Assert.False(strip.IsActivePillMoving);
        Assert.True(strip.Version >= 0);

        // Switching to tab 0 glides continuously and invalidates PaintVersion while moving.
        strip.Selected = 0;
        strip.UpdateTree(STEP);
        Assert.True(strip.IsActivePillMoving);
        Assert.Equal(-1, strip.Version);
        Assert.InRange(strip.ActivePillX, tab0X + 1.0f, tab2X - 1.0f);

        for (int i = 0; i < 90 && strip.IsActivePillMoving; i++)
            strip.UpdateTree(STEP);

        Assert.False(strip.IsActivePillMoving);
        Assert.Equal(tab0X, strip.ActivePillX, 2);
        long settledV1 = strip.Version;
        Assert.True(settledV1 >= 0);
        Assert.Equal(settledV1, strip.Version);

        // MotionSpeed == 0 snaps immediately.
        compositor.AnimationSpeed = 0.0f;
        strip.Selected = 2;
        strip.UpdateTree(STEP);
        Assert.False(strip.IsActivePillMoving);
        Assert.Equal(tab2X, strip.ActivePillX, 2);
    }

    [Fact]
    public void TabPanel_sliding_pill_and_fold_spring_behave_smoothly_and_snap_when_motion_off()
    {
        var (compositor, module, skin) = MakeHost();
        var panel = module.AddComponent(new InspectableTabPanel
        {
            Size = new Vector2(420.0f, 220.0f),
            Tabs = ["Output", "Terminal", "Problems"],
            Selected = 1
        });
        panel.Add(new Panel { Size = new Vector2(400.0f, 160.0f) });
        panel.Add(new Panel { Size = new Vector2(400.0f, 160.0f) });
        panel.Add(new Panel { Size = new Vector2(400.0f, 160.0f) });

        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(420.0f, 220.0f)));

        // First paint snaps directly to tab 1.
        var draw = new UIDrawList();
        draw.Begin(skin);
        panel.Draw(draw);
        draw.End();

        float tab1LocalX = panel.TabBounds(1).Min.X - panel.HeaderBounds.Min.X;
        float tab2LocalX = panel.TabBounds(2).Min.X - panel.HeaderBounds.Min.X;
        Assert.Equal(tab1LocalX, panel.ActivePillX, 2);
        Assert.False(panel.IsActivePillMoving);

        // Switching to tab 2 glides smoothly.
        panel.Selected = 2;
        panel.UpdateTree(STEP);
        Assert.True(panel.IsActivePillMoving);
        Assert.InRange(panel.ActivePillX, tab1LocalX + 0.5f, tab2LocalX - 0.5f);

        for (int i = 0; i < 90 && panel.IsActivePillMoving; i++)
            panel.UpdateTree(STEP);
        Assert.Equal(tab2LocalX, panel.ActivePillX, 2);

        // Folding via spring settles well within 0.35s.
        panel.Folded = true;
        Assert.True(panel.IsFolding);
        int foldSteps = 0;
        while (panel.IsFolding && foldSteps < 30)
        {
            panel.UpdateTree(STEP);
            foldSteps++;
        }
        Assert.False(panel.IsFolding);
        Assert.Equal(1.0f, panel.FoldAmount);
        Assert.True(foldSteps * STEP <= 0.40f, $"TabPanel fold spring took {foldSteps * STEP:F2}s.");

        // MotionSpeed == 0 snaps immediately.
        compositor.AnimationSpeed = 0.0f;
        panel.Folded = false;
        Assert.False(panel.IsFolding);
        Assert.Equal(0.0f, panel.FoldAmount);
        panel.Selected = 0;
        panel.UpdateTree(STEP);
        float tab0LocalX = panel.TabBounds(0).Min.X - panel.HeaderBounds.Min.X;
        Assert.Equal(tab0LocalX, panel.ActivePillX, 2);
    }

    [Fact]
    public void ListBox_sliding_selection_pill_snaps_on_first_paint_glides_on_change_and_reuses_when_settled()
    {
        var (compositor, module, skin) = MakeHost();
        var listBox = module.AddComponent(new InspectableListBox
        {
            Items = ["One", "Two", "Three", "Four", "Five"],
            Rows = 5,
            Index = 3,
            Size = new Vector2(240.0f, 160.0f)
        });
        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(240.0f, 160.0f)));

        // First paint snaps immediately to row 3.
        var draw = new UIDrawList();
        draw.Begin(skin);
        listBox.Draw(draw);
        draw.End();

        Assert.Equal(3.0f, listBox.SelectionPillRow, 3);
        Assert.False(listBox.IsSelectionPillMoving);
        Assert.True(listBox.Version >= 0);

        // Moving to row 0 glides continuously and invalidates PaintVersion while moving.
        listBox.Choose(0);
        listBox.UpdateTree(STEP);
        Assert.True(listBox.IsSelectionPillMoving);
        Assert.Equal(-1, listBox.Version);
        Assert.InRange(listBox.SelectionPillRow, 0.05f, 2.95f);

        for (int i = 0; i < 90 && listBox.IsSelectionPillMoving; i++)
            listBox.UpdateTree(STEP);

        Assert.False(listBox.IsSelectionPillMoving);
        Assert.Equal(0.0f, listBox.SelectionPillRow, 3);
        long settled = listBox.Version;
        Assert.True(settled >= 0);
        Assert.Equal(settled, listBox.Version);

        // MotionSpeed == 0 snaps immediately.
        compositor.AnimationSpeed = 0.0f;
        listBox.Choose(4);
        listBox.UpdateTree(STEP);
        Assert.False(listBox.IsSelectionPillMoving);
        Assert.Equal(4.0f, listBox.SelectionPillRow, 3);
    }

    [Fact]
    public void MenuPanel_highlight_springs_and_submenu_exit_paints_without_accepting_hits()
    {
        var rootMenu = new Menu("File");
        rootMenu.Add("Open", () => { });
        Menu sub = rootMenu.AddMenu("Open Recent");
        sub.Add("Alpha.cs", () => { });
        sub.Add("Beta.cs", () => { });
        rootMenu.Add("Save", () => { });

        var frame = new UIRect(new Vector2(-500.0f), new Vector2(500.0f));
        var panel = new MenuPanel(rootMenu, FontSkin, 0.0f, MenuPlacement.AtPoint, new UIRect(Vector2.Zero, Vector2.Zero), frame);

        UIRect item0 = panel.ItemBounds(FontSkin, 0);
        UIRect item2 = panel.ItemBounds(FontSkin, 2);

        // First highlight paint snaps immediately to item 0.
        var list = new UIDrawList();
        list.Begin(FontSkin, dt: STEP, clock: 1.0f);
        panel.Paint(list, item0.Center);
        list.End();
        Assert.Equal(item0.Min.Y + 1.0f, panel.HighlightRect.Min.Y, 2);

        // Moving pointer to item 2 glides continuously via Snappy spring.
        list.Begin(FontSkin, dt: STEP, clock: 1.0f + STEP);
        panel.Paint(list, item2.Center);
        list.End();
        Assert.InRange(panel.HighlightRect.Min.Y, item2.Min.Y + 2.0f, item0.Min.Y);

        // Opening submenu, then closing it transfers old submenu into closingChild while synchronously rejecting hits.
        Assert.True(panel.OpenSubmenuOf(FontSkin, frame, "Open Recent"));
        Assert.Same(sub, panel.OpenSubmenu);
        UIRect subBounds = panel.AllBounds().Last();
        Assert.True(panel.Contains(subBounds.Center));

        panel.CloseChild();
        Assert.Null(panel.OpenSubmenu);
        Assert.False(panel.Contains(subBounds.Center));
        Assert.Null(panel.Pick(FontSkin, subBounds.Center, out bool inside));
        Assert.False(inside);
        Assert.True(panel.HasClosingChild);

        // Painting during exit window keeps closingChild alive and emits its quads.
        list.Begin(FontSkin, dt: STEP, clock: 2.0f);
        panel.Paint(list, item0.Center);
        list.End();
        int quadsDuringExit = list.Items.Length;
        Assert.True(panel.HasClosingChild);

        // Past EXIT_TIME, closingChild finishes and is cleared.
        list.Begin(FontSkin, dt: STEP, clock: 2.0f + UIDrawList.EXIT_TIME + 0.05f);
        panel.Paint(list, item0.Center);
        list.End();
        Assert.False(panel.HasClosingChild);
        Assert.True(quadsDuringExit > list.Items.Length);
    }

    [Fact]
    public void UIChooser_dynamic_height_spring_interpolates_smoothly_and_snaps_when_motion_off()
    {
        var (compositor, module, skin) = MakeHost();
        compositor.AnimationSpeed = 1.0f;

        var screen = UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600));
        module.Layout(screen, skin);

        var choices = Enumerable.Range(0, 10)
            .Select(i => new UIChoice($"Command {i:D2}", () => { }))
            .ToList();

        var dialog = UIChooser.Show(module, "Commands", "", choices);
        void Layout() => module.Layout(screen, skin);

        // First open snaps directly to full 10-row height.
        Layout();
        float fullHeight = dialog.Card.Bounds.Height;
        Assert.True(fullHeight > 200.0f);

        // Narrow to 1 match: height glides smoothly down over ticks rather than jumping in 1 frame.
        var box = All(dialog).OfType<TextBox>().Single();
        box.Text = "Command 00";
        box.OnChanged!(box.Text);
        Layout();
        Assert.Equal(fullHeight, dialog.Card.Bounds.Height, 1);

        dialog.UpdateTree(STEP);
        Layout();
        float midHeight = dialog.Card.Bounds.Height;
        Assert.True(midHeight < fullHeight - 1.0f, $"Expected midHeight ({midHeight}) < fullHeight ({fullHeight}).");

        for (int i = 0; i < 60; i++)
        {
            dialog.UpdateTree(STEP);
            Layout();
        }
        float narrowedHeight = dialog.Card.Bounds.Height;
        Assert.True(narrowedHeight < midHeight, $"Expected narrowedHeight ({narrowedHeight}) < midHeight ({midHeight}).");

        // MotionSpeed == 0 snaps height immediately on query change.
        compositor.AnimationSpeed = 0.0f;
        box.Text = string.Empty;
        box.OnChanged!(box.Text);
        Layout();
        Assert.Equal(fullHeight, dialog.Card.Bounds.Height, 1);

        dialog.Close();
    }

    [Fact]
    public void UIDialog_palette_uses_snappy_spring_entrance_and_velocity_preserving_exit()
    {
        var (compositor, module, skin) = MakeHost();
        compositor.AnimationSpeed = 1.0f;

        int closedCount = 0;
        var palette = UIDialog.ShowPalette(module, "Quick Open", new DialogChoice("Cancel"));
        palette.Closed = () => closedCount++;

        Assert.Equal(0.97f, palette.Card.VisualScale.X, 3);
        Assert.Equal(8.0f, palette.Card.VisualOffset.Y, 3);
        Assert.Equal(0.0f, palette.Card.Opacity, 3);

        // Advance partway through entrance.
        for (int i = 0; i < 4; i++)
            palette.UpdateTree(STEP);
        Assert.InRange(palette.Card.VisualScale.X, 0.972f, 1.02f);
        Assert.InRange(palette.Card.Opacity, 0.1f, 1.0f);

        // Close mid-entrance: synchronous close contracts hold, parent stays attached until exit settles.
        palette.Close();
        Assert.False(palette.IsOpen);
        Assert.Equal(1, closedCount);
        Assert.NotNull(palette.Parent);

        for (int i = 0; i < 60 && palette.Parent is not null; i++)
            palette.UpdateTree(STEP);
        Assert.Null(palette.Parent);
    }

    [Fact]
    public void Button_press_hold_squishes_to_tactile_scale_and_springs_back_on_release()
    {
        var (compositor, module, skin) = MakeHost();
        compositor.AnimationSpeed = 1.0f;
        var button = module.AddComponent(new Button("Save") { Size = new Vector2(120.0f, 34.0f) });
        var paintVersionProp = typeof(UIComponent).GetProperty("PaintVersion", BindingFlags.Instance | BindingFlags.NonPublic)!;
        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 600.0f)));

        // Settle initial frame.
        button.UpdateTree(STEP);
        Assert.Equal(1.0f, button.VisualScale.X, 3);

        // Press and hold while hovered.
        typeof(UIComponent).GetProperty(nameof(UIComponent.IsHovered))!.SetValue(button, true);
        typeof(UIComponent).GetProperty(nameof(UIComponent.IsPressed))!.SetValue(button, true);

        for (int i = 0; i < 45; i++)
            button.UpdateTree(STEP);

        Assert.Equal(0.975f, button.PressScale, 3);
        Assert.Equal(0.975f, button.VisualScale.X, 3);
        Assert.Equal(1.0f, button.PressDepth, 2);

        // Release and verify smooth return to 1.0.
        typeof(UIComponent).GetProperty(nameof(UIComponent.IsPressed))!.SetValue(button, false);
        button.UpdateTree(STEP);
        Assert.InRange(button.VisualScale.X, 0.976f, 1.02f);

        for (int i = 0; i < 60; i++)
            button.UpdateTree(STEP);

        Assert.Equal(1.0f, button.PressScale, 3);
        Assert.Equal(1.0f, button.VisualScale.X, 3);
        Assert.Equal(0.0f, button.PressDepth, 3);
        Assert.True((long)paintVersionProp.GetValue(button)! >= 0);

        // MotionSpeed == 0 disables squish and keeps VisualScale at 1.0.
        compositor.AnimationSpeed = 0.0f;
        typeof(UIComponent).GetProperty(nameof(UIComponent.IsPressed))!.SetValue(button, true);
        button.UpdateTree(STEP);
        Assert.Equal(1.0f, button.VisualScale.X, 3);
        Assert.Equal(1.0f, button.PressDepth, 3);
    }

    [Fact]
    public void CodeEditor_TriggerMatchPulse_animates_invalidates_PaintVersion_and_settles_to_idle_reuse()
    {
        var (compositor, module, skin) = MakeHost();
        compositor.AnimationSpeed = 1.0f;

        var editor = module.AddComponent(new CodeEditor("let alpha = 42;\nlet beta = alpha + 1;")
        {
            Size = new Vector2(480.0f, 220.0f),
            Highlight = false
        });
        module.Root.MeasureTree(skin);
        module.Root.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(480.0f, 220.0f)));

        var draw = new UIDrawList();
        draw.Begin(skin, frame: 1, dt: STEP, clock: 1.0f);
        editor.PaintTree(draw);
        draw.End();
        int restingQuads = draw.Items.Length;

        long idleVersion = editor.CurrentPaintVersion;
        Assert.True(idleVersion >= 0);

        // TriggerMatchPulse starts spring bounce, invalidates PaintVersion, and paints rounded pulse badge.
        editor.TriggerMatchPulse(0, 4, 9);
        Assert.True(editor.IsMatchPulseActive);
        Assert.Equal(-1, editor.CurrentPaintVersion);

        draw.Begin(skin, frame: 2, dt: STEP, clock: 1.0f + STEP);
        editor.PaintTree(draw);
        draw.End();
        Assert.True(draw.Items.Length >= restingQuads + 2, "Expected RoundRect + RoundOutline pulse badge quads.");

        // Stepping to completion settles springs and restores static PaintVersion reuse.
        for (int i = 0; i < 120 && editor.IsMatchPulseActive; i++)
            editor.UpdateTree(STEP);

        Assert.False(editor.IsMatchPulseActive);
        long settledVersion = editor.CurrentPaintVersion;
        Assert.True(settledVersion >= 0);
        Assert.Equal(settledVersion, editor.CurrentPaintVersion);

        // FindNext auto-triggers pulse when motion is enabled.
        editor.FindQuery = "beta";
        Assert.True(editor.FindNext());
        Assert.True(editor.IsMatchPulseActive);

        // Settle, then disable motion: TriggerMatchPulse becomes an instant no-op.
        compositor.AnimationSpeed = 0.0f;
        editor.UpdateTree(STEP);
        Assert.False(editor.IsMatchPulseActive);

        editor.TriggerMatchPulse(0, 4, 9);
        Assert.False(editor.IsMatchPulseActive);
    }

    [Fact]
    public void UIOverscroll_absorbs_trailing_momentum_so_bounce_fires_once_per_flick()
    {
        var over = new UIOverscroll();
        UIWheel.Precise = true;
        UIWheel.Page = false;
        UIWheel.Gliding = true;
        UIWheel.Held = false;
        try
        {
            float position = 500.0f;
            const float most = 500.0f;
            const float extent = 400.0f;

            // First momentum hit at boundary triggers a single bounce and sets the absorption latch.
            over.Scroll(ref position, 25.0f, most, extent, speed: 1.0f);
            Assert.True(over.Active);

            // Step once so Stretch rises from the initial bounce impulse.
            over.Step(STEP, speed: 1.0f);
            Assert.True(MathF.Abs(over.Stretch) > 0.0f);

            // Subsequent trailing native momentum events must be absorbed, not re-kick the spring.
            int directionFlips = 0;
            float prevVel = 0.0f;
            for (int i = 0; i < 40; i++)
            {
                over.Scroll(ref position, 20.0f, most, extent, speed: 1.0f);
                float before = over.Stretch;
                over.Step(STEP, speed: 1.0f);
                float vel = over.Stretch - before;
                if (i > 1 && prevVel < -0.01f && vel > 0.01f)
                    directionFlips++;
                prevVel = vel;
            }

            Assert.Equal(0, directionFlips);
        }
        finally
        {
            UIWheel.Precise = false;
            UIWheel.Page = false;
            UIWheel.Gliding = false;
            UIWheel.Held = false;
        }
    }

    [Fact]
    public void UIInBetween_combined_shift_and_offset_is_monotonic_across_half_pixel_boundaries()
    {
        var older = new UIFrame(
            Key: new Vector2(1, 0),
            Parent: -1,
            Shift: Vector2.Zero,
            VisualScale: Vector2.One,
            VisualOffset: Vector2.Zero,
            Scale: Vector2.One,
            Origin: Vector2.Zero);

        // Both Shift and VisualOffset move by 0.6 px: individually rounded they'd jump by 0 then 2 (non-uniform);
        // combined they move smoothly by 1.2 px total.
        var newer = older with
        {
            Shift = new Vector2(0.0f, 0.6f),
            VisualOffset = new Vector2(0.0f, 0.6f)
        };

        float prevTotal = float.NegativeInfinity;
        for (int i = 0; i <= 20; i++)
        {
            float t = i / 20.0f;
            UIFrame mid = UIInBetween.Between(in older, in newer, t);
            float total = mid.Shift.Y + mid.VisualOffset.Y;
            Assert.True(total >= prevTotal - 1e-4f, $"Combined translation regressed at t={t}: {prevTotal} -> {total}");
            prevTotal = total;
        }
    }
}
