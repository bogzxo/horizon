using System.Numerics;
using System.Reflection;

using Horizon.Engine;
using Horizon.Platform;
using Horizon.Rendering;
using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

[Collection("UI focus restoration")]
public sealed class AppleSpringsAndSheetsTests : IDisposable
{
    private const float STEP = 1.0f / 60.0f;

    private readonly UICompositor compositor = new(new Camera2D(new Vector2(800, 600)));
    private readonly UIModule module;
    private readonly bool savedMotion = UIDrawList.Motion;
    private readonly Action<UIChoice, UIRect>? savedQuickLook = UIChooser.OnQuickLook;
    private readonly Func<string, UIChoice?>? savedInlineEvaluate = UIChooser.OnInlineEvaluate;
    private static readonly UISkin Skin = new(new UIFont(Path.GetTempPath(), "no-font-here.ttf"));

    private sealed class Block : UIComponent;

    public AppleSpringsAndSheetsTests()
    {
        UIDrawList.Motion = true;
        UIChooser.OnQuickLook = null;
        UIChooser.OnInlineEvaluate = null;
        module = compositor.CreateModule();
    }

    private void LayoutModule()
    {
        module.Root.MeasureTree(Skin);
        module.Root.ArrangeTree(UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600)));
    }

    private static void Layout(UIComponent root)
    {
        root.MeasureTree(null!);
        root.ArrangeTree(UIRect.FromCenter(Vector2.Zero, root.DesiredSize));
    }

    private static IEnumerable<UIComponent> All(UIComponent component) =>
        component.Children.SelectMany(child => new[] { child }.Concat(All(child)));

    [Theory]
    [InlineData(0.86f)] // Underdamped
    [InlineData(1.0f)]  // Critically damped
    [InlineData(1.4f)]  // Overdamped
    public void UISpring_converges_to_target_and_settles_with_exact_snap(float dampingRatio)
    {
        var spring = new UISpring(0.0f);
        Assert.True(spring.IsSettled);

        spring.SetTarget(1.0f);
        Assert.False(spring.IsSettled);

        bool moving = true;
        int steps = 0;
        while (moving && steps < 300)
        {
            moving = spring.Step(STEP, response: 0.26f, dampingRatio: dampingRatio, speedScale: 1.0f);
            steps++;
        }

        Assert.False(moving);
        Assert.True(steps > 1 && steps < 300);
        Assert.True(spring.IsSettled);
        Assert.Equal(1.0f, spring.Value);
        Assert.Equal(0.0f, spring.Velocity);
    }

    [Fact]
    public void UISpring_preserves_velocity_across_mid_flight_retarget()
    {
        var spring = new UISpring(0.0f);
        spring.SetTarget(1.0f);

        for (int i = 0; i < 4; i++)
            spring.Step(STEP, response: 0.26f, dampingRatio: 0.86f);

        float valueBefore = spring.Value;
        float velocityBefore = spring.Velocity;
        Assert.True(velocityBefore > 0.5f);

        spring.SetTarget(0.0f);
        Assert.Equal(valueBefore, spring.Value);
        Assert.Equal(velocityBefore, spring.Velocity);

        // Over a tiny step, positive momentum carries smoothly before reversing toward 0.
        spring.Step(0.002f, response: 0.26f, dampingRatio: 0.86f);
        Assert.True(spring.Value > valueBefore);

        for (int i = 0; i < 240 && !spring.IsSettled; i++)
            spring.Step(STEP, response: 0.26f, dampingRatio: 0.86f);

        Assert.True(spring.IsSettled);
        Assert.Equal(0.0f, spring.Value);
        Assert.Equal(0.0f, spring.Velocity);
    }

    [Fact]
    public void UISpring_snaps_instantly_when_speed_scale_is_zero()
    {
        var spring = new UISpring(0.0f);
        spring.SetTarget(42.0f);

        bool moving = spring.Step(STEP, response: 0.26f, dampingRatio: 0.86f, speedScale: 0.0f);

        Assert.False(moving);
        Assert.True(spring.IsSettled);
        Assert.Equal(42.0f, spring.Value);
        Assert.Equal(0.0f, spring.Velocity);
    }

    [Fact]
    public void UISpring2D_converges_and_UICorners_concentric_formula()
    {
        var spring = new UISpring2D(Vector2.Zero);
        spring.SetTarget(new Vector2(100.0f, -50.0f));

        bool moving = true;
        for (int i = 0; i < 300 && moving; i++)
            moving = spring.Step(STEP, response: 0.22f, dampingRatio: 0.88f);

        Assert.False(moving);
        Assert.True(spring.IsSettled);
        Assert.Equal(new Vector2(100.0f, -50.0f), spring.Value);

        Assert.Equal(0.0f, UICorners.Concentric(0.0f, 4.0f));
        Assert.Equal(0.0f, UICorners.Concentric(-2.0f, 4.0f));
        Assert.Equal(12.0f, UICorners.Concentric(16.0f, 4.0f));
        Assert.Equal(4.0f, UICorners.Concentric(10.0f, 8.0f));
        Assert.Equal(2.0f, UICorners.Concentric(10.0f, 8.0f, minRadius: 2.0f));
        Assert.Equal(16.0f, UICorners.Concentric(16.0f, -3.0f));
    }

    [Fact]
    public void UIComponent_sliding_is_symmetric_and_continuous_on_mid_flight_reversal()
    {
        var row = new StackPanel { Direction = UIDirection.Horizontal, Spacing = 0.0f };
        var side = row.Add(new Panel { Slide = UISlide.Left });
        side.Add(new Block { Size = new Vector2(100.0f, 50.0f) });
        Layout(row);

        // Close from rest for 4 steps and measure displacement from 1.0.
        side.Show(false);
        for (int i = 0; i < 4; i++)
        {
            row.UpdateTree(1.0f / 120.0f);
            Layout(row);
        }
        float closedDelta = 1.0f - side.SlideAmount;
        Assert.InRange(side.SlideAmount, 0.05f, 0.95f);

        // Reverse mid-flight back to open: SlideAmount must not snap.
        float beforeReverse = side.SlideAmount;
        side.Show(true);
        Assert.Equal(beforeReverse, side.SlideAmount, 5);
        Assert.True(side.Shown && side.Sliding && side.Visible);

        for (int i = 0; i < 60 && side.Sliding; i++)
        {
            row.UpdateTree(1.0f / 120.0f);
            Layout(row);
        }
        Assert.False(side.Sliding);
        Assert.True(side.Visible);
        Assert.Equal(1.0f, side.SlideAmount);

        // Open from rest for the same 4 steps and verify symmetric displacement.
        side.Show(false, instantly: true);
        Layout(row);
        side.Show(true);
        for (int i = 0; i < 4; i++)
        {
            row.UpdateTree(1.0f / 120.0f);
            Layout(row);
        }
        float openedDelta = side.SlideAmount;
        Assert.Equal(closedDelta, openedDelta, 4);
    }

    [Fact]
    public void A_drawer_surface_slides_with_its_full_width_content()
    {
        var row = new StackPanel { Direction = UIDirection.Horizontal, Spacing = 0.0f };
        var side = row.Add(new MovingSurfacePanel { Slide = UISlide.Left, SlideAsUnit = true, Inset = 5.0f });
        var child = side.Add(new Block { Size = new Vector2(100.0f, 50.0f) });
        var middle = row.Add(new Panel { Size = new Vector2(200.0f, 50.0f) });
        Layout(row);

        side.Show(false);
        row.UpdateTree(1.0f / 30.0f);
        Layout(row);

        Assert.InRange(side.Bounds.Width, 5.0f, 95.0f);
        Assert.Equal(100.0f, child.Bounds.Width, 3);
        Assert.Equal(child.Bounds.Min.X + 5.0f, side.Surface.Min.X, 3);
        Assert.Equal(child.Bounds.Max.X - 5.0f, side.Surface.Max.X, 3);
        Assert.Equal(side.Bounds.Max.X, middle.Bounds.Min.X, 3);
    }

    private sealed class MovingSurfacePanel : Panel
    {
        internal UIRect Surface => SurfaceBounds;
    }

    [Fact]
    public void WindowPanel_motion_is_interruptible_without_snapping_on_reopen()
    {
        var host = new Panel();
        var window = host.Add(new WindowPanel("Tools") { Size = new Vector2(300.0f, 200.0f) });

        // Settle entrance.
        for (int i = 0; i < 60; i++)
            host.UpdateTree(STEP);
        Assert.Equal(1.0f, window.Opacity, 3);

        // Begin closing and advance mid-close.
        window.Close();
        Assert.True(window.Leaving);
        for (int i = 0; i < 2; i++)
            host.UpdateTree(STEP);

        float opacityMidClose = window.Opacity;
        float scaleMidClose = window.VisualScale.X;
        Assert.InRange(opacityMidClose, 0.05f, 0.95f);

        // Interrupt close by bringing back to front: must continue from current values without snapping to 0.
        window.BringToFront();
        Assert.False(window.Leaving);
        Assert.Equal(opacityMidClose, window.Opacity, 4);
        Assert.Equal(scaleMidClose, window.VisualScale.X, 4);

        for (int i = 0; i < 60; i++)
            host.UpdateTree(STEP);

        Assert.True(window.Visible);
        Assert.Equal(1.0f, window.Opacity, 4);
        Assert.Equal(Vector2.One, window.VisualScale);
        Assert.Equal(Vector2.Zero, window.VisualOffset);
    }

    [Fact]
    public void UIDialog_ShowSheet_sets_top_anchor_and_positions_under_title_bar()
    {
        UIDrawList.Motion = false;
        var titleBar = module.AddComponent(new TitleBar { Title = "Hex", Anchor = Origin.Top, Height = 36.0f, PixelSized = false });
        LayoutModule();
        Assert.True(titleBar.Bounds.Height > 0.0f);

        var sheet = UIDialog.ShowSheet(module, "Save changes", "Unsaved edits exist.", new DialogChoice("Save"), new DialogChoice("Cancel"));

        Assert.True(sheet.IsSheet);
        Assert.Equal(Origin.Top, sheet.Card.Anchor);
        Assert.Equal(Origin.Top, sheet.Card.Pivot);
        Assert.Equal(new Vector2(0.0f, -titleBar.Bounds.Height), sheet.Card.Position);
        Assert.Equal(UIScrim.Shade * 0.75f, sheet.Color);

        // Hidden title bar falls back to 0 offset.
        sheet.Close();
        titleBar.Visible = false;
        var topSheet = UIDialog.ShowSheet(module, "Top", "No bar", new DialogChoice("OK"));
        Assert.True(topSheet.IsSheet);
        Assert.Equal(Vector2.Zero, topSheet.Card.Position);
    }

    [Fact]
    public void UIDialog_Shake_oscillates_and_settles_back_to_zero()
    {
        compositor.AnimationSpeed = 1.0f;
        var dialog = UIDialog.Show(module, "Passcode", "Enter passcode.", new DialogChoice("OK"));

        dialog.Shake();
        dialog.UpdateTree(STEP);
        Assert.True(MathF.Abs(dialog.Card.VisualOffset.X) > 0.1f);

        for (int i = 0; i < 30; i++)
            dialog.UpdateTree(STEP);

        Assert.Equal(0.0f, dialog.Card.VisualOffset.X);

        // AnimationSpeed == 0 produces an instant no-op offset.
        compositor.AnimationSpeed = 0.0f;
        dialog.Shake();
        dialog.UpdateTree(STEP);
        Assert.Equal(0.0f, dialog.Card.VisualOffset.X);
    }

    [Fact]
    public void UIChooser_QuickLook_triggers_on_empty_space_and_preserves_mid_query_space()
    {
        UIDrawList.Motion = false;
        UIChoice? lookedChoice = null;
        UIRect lookedBounds = default;
        int calls = 0;
        UIChooser.OnQuickLook = (choice, bounds) =>
        {
            calls++;
            lookedChoice = choice;
            lookedBounds = bounds;
        };

        var dialog = UIChooser.Show(
            module,
            "Quick Open",
            "",
            new List<UIChoice> { new("Program.cs", () => { }), new("App.cs", () => { }) });
        LayoutModule();

        var box = All(dialog).OfType<TextBox>().Single();
        box.OnTextInput(' ');

        Assert.Equal(1, calls);
        Assert.Equal("Program.cs", lookedChoice?.Text);
        Assert.Equal(dialog.Card.Bounds, lookedBounds);
        Assert.Equal(string.Empty, box.Text);

        // Space mid-query types normally and does not trigger Quick Look.
        box.OnTextInput('a');
        box.OnTextInput(' ');
        Assert.Equal(1, calls);
        Assert.Equal("a ", box.Text);
    }

    [Fact]
    public void UIChooser_OnInlineEvaluate_prepends_row_zero_and_handles_narrow_search_and_cleanup()
    {
        UIDrawList.Motion = false;
        int evalInvocations = 0;
        int inlinePicked = 0;
        int normalPicked = 0;

        UIChooser.OnInlineEvaluate = q =>
        {
            evalInvocations++;
            return q.Trim() == "2+2"
                ? new UIChoice("= 4", () => inlinePicked++) { Id = "inline:4", Detail = "Calculator" }
                : null;
        };

        var dialog = UIChooser.Show(
            module,
            "Quick Open",
            "",
            new List<UIChoice> { new("Program.cs", () => normalPicked++) },
            prefixed: prefix => prefix == '>' ? [new UIChoice("Build", () => { })] : null);
        LayoutModule();

        var box = All(dialog).OfType<TextBox>().Single();
        var list = All(dialog).OfType<ListBox>().Single();

        // Empty query must not invoke OnInlineEvaluate.
        Assert.Equal(0, evalInvocations);
        Assert.Equal(["Program.cs"], list.Items);

        // Unprefixed non-empty query prepends inline choice at row 0 and selects it.
        box.Text = "2+2";
        box.OnChanged!(box.Text);
        Assert.Equal(1, evalInvocations);
        Assert.Equal("inline:4", list.Items[0]);
        Assert.Equal(0, list.Index);

        // Prefixed mode must not invoke OnInlineEvaluate.
        box.Text = ">2+2";
        box.OnChanged!(box.Text);
        Assert.Equal(1, evalInvocations);

        // Switching back to empty clears stale inline state without invoking evaluator.
        box.Text = "   ";
        box.OnChanged!(box.Text);
        Assert.Equal(1, evalInvocations);
        Assert.Equal(["Program.cs"], list.Items);

        // Re-entering expression and submitting executes the inline choice.
        box.Text = "2+2";
        box.OnChanged!(box.Text);
        box.OnSubmitted!(box.Text);
        Assert.False(dialog.IsOpen);
        Assert.Equal(1, inlinePicked);
        Assert.Equal(0, normalPicked);

        // Async search path (TakeFound) also prepends inline evaluation at row 0 and selects it.
        var gate = new ManualResetEventSlim(false);
        var asyncDialog = UIChooser.Show(
            module,
            "Search",
            "",
            new List<UIChoice>(),
            searched: prefix => prefix == '\0'
                ? (q, _) =>
                {
                    gate.Wait(TimeSpan.FromSeconds(5));
                    return [new UIChoice("File2.cs", () => normalPicked++)];
                }
                : null);

        var asyncBox = All(asyncDialog).OfType<TextBox>().Single();
        var asyncList = All(asyncDialog).OfType<ListBox>().Single();
        asyncBox.Text = "2+2";
        asyncBox.OnChanged!(asyncBox.Text);
        gate.Set();

        for (int i = 0; i < 200 && asyncList.Items.Length == 0; i++)
        {
            Thread.Sleep(5);
            asyncDialog.UpdateTree(STEP);
        }

        Assert.Equal(2, asyncList.Items.Length);
        Assert.Equal("inline:4", asyncList.Items[0]);
        Assert.Equal(0, asyncList.Index);
        asyncDialog.Close();
    }

    [Fact]
    public void UIDialog_glass_card_uses_crystal_rim_and_sheet_uses_elevated_lift_and_upward_close()
    {
        UIDrawList.Motion = false;
        var darkSkin = new UISkin(new UIFont(Path.GetTempPath(), "no-font-here.ttf"));
        darkSkin.Palette.Panel = new Vector4(0.10f, 0.12f, 0.17f, 1.0f);
        darkSkin.Palette.Text = new Vector4(0.92f, 0.94f, 0.98f, 1.0f);
        Assert.True(darkSkin.Palette.IsDark);

        var lightSkin = new UISkin(new UIFont(Path.GetTempPath(), "no-font-here.ttf"));
        lightSkin.Palette.Panel = new Vector4(0.95f, 0.96f, 0.98f, 1.0f);
        lightSkin.Palette.Field = new Vector4(0.95f, 0.96f, 0.98f, 1.0f);
        lightSkin.Palette.Text = new Vector4(0.10f, 0.12f, 0.16f, 1.0f);
        Assert.False(lightSkin.Palette.IsDark);

        var sheet = UIDialog.ShowSheet(module, "Sheet", "Body", new DialogChoice("OK"));
        sheet.Glass = UIGlass.Frosted;
        sheet.UpdateTree(0.5f);
        LayoutModule();

        var draw = new UIDrawList();
        draw.Begin(darkSkin);
        module.Paint(draw);
        draw.End();

        Assert.Equal(new Vector4(1.0f, 1.0f, 1.0f, 0.24f), sheet.Card.Outline);
        Assert.Equal(34.0f, sheet.Card.Lift);

        draw.Begin(lightSkin);
        module.Paint(draw);
        draw.End();

        Assert.Equal(new Vector4(1.0f, 1.0f, 1.0f, 0.72f), sheet.Card.Outline);

        // Closing a sheet with motion enabled slides upward (positive Y in Y-up UI coordinates).
        UIDrawList.Motion = true;
        compositor.AnimationSpeed = 1.0f;
        sheet.Close();
        sheet.UpdateTree(0.05f);
        Assert.True(sheet.Card.VisualOffset.Y > 0.0f);
    }

    private sealed class RecordingHaptics : IPlatformHaptics
    {
        public List<HapticPattern> Patterns { get; } = [];
        public void Perform(HapticPattern pattern) => Patterns.Add(pattern);
    }

    private static (UICompositor Compositor, UIModule Module, UISkin Skin) MakeSkinnedHost()
    {
        var skin = new UISkin(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));
        var host = new UICompositor(new Camera2D(new Vector2(800, 600)));
        typeof(UICompositor).GetField("skin", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(host, skin);
        return (host, host.CreateModule(), skin);
    }

    [Fact]
    public void Notifications_swipe_right_dismisses_snaps_back_and_preserves_taps()
    {
        var (host, mod, skin) = MakeSkinnedHost();
        host.AnimationSpeed = 1.0f;
        var toasts = mod.AddComponent(new Notifications
        {
            Anchor = Origin.BottomRight,
            Pivot = Origin.BottomRight,
            Position = new Vector2(-12.0f, 40.0f),
            Width = 360.0f
        });

        int actionFired = 0;
        UINotification tapCard = toasts.Show("Saved file", actions: [("Undo", () => actionFired++)]);
        mod.Root.MeasureTree(skin);
        mod.Root.ArrangeTree(UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600)));
        toasts.UpdateTree(STEP);

        // Movement below 5px preserves action button tap cleanly without initiating a swipe.
        UIRect actionBounds = toasts.ActionBoundsOf(tapCard, 0);
        Assert.True(actionBounds.Width > 0.0f);
        toasts.OnPointerDown(actionBounds.Center);
        toasts.OnPointerDrag(actionBounds.Center + new Vector2(3.5f, 0.0f));
        Assert.Equal(0.0f, tapCard.SwipeOffset);
        toasts.OnPointerUp(actionBounds.Center + new Vector2(3.5f, 0.0f));
        Assert.True(tapCard.Closed);
        Assert.Equal(1, actionFired);

        // Movement below 5px on the close icon closes the card cleanly.
        UINotification closeCard = toasts.Show("Close me");
        mod.Root.MeasureTree(skin);
        mod.Root.ArrangeTree(UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600)));
        toasts.UpdateTree(STEP);
        UIRect closeCardBounds = toasts.CardBoundsOf(closeCard);
        Vector2 closeCenter = new(closeCardBounds.Max.X - 19.0f, closeCardBounds.Max.Y - 19.0f);
        toasts.OnPointerDown(closeCenter);
        toasts.OnPointerDrag(closeCenter + new Vector2(2.0f, 0.0f));
        toasts.OnPointerUp(closeCenter + new Vector2(2.0f, 0.0f));
        Assert.True(closeCard.Closed);

        // Sub-threshold rightward drag (< 88px) snaps back via SwipeSpring; leftward drag resists at 0.22x.
        UINotification swipeCard = toasts.Show("Swipe test");
        mod.Root.MeasureTree(skin);
        mod.Root.ArrangeTree(UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600)));
        toasts.UpdateTree(STEP);
        UIRect cardBounds = toasts.CardBoundsOf(swipeCard);

        toasts.OnPointerDown(cardBounds.Center);
        toasts.OnPointerDrag(cardBounds.Center + new Vector2(-40.0f, 0.0f));
        Assert.Equal(-40.0f * 0.22f, swipeCard.SwipeOffset, 4);

        toasts.OnPointerDrag(cardBounds.Center + new Vector2(50.0f, 0.0f));
        Assert.Equal(50.0f, swipeCard.SwipeOffset, 4);

        toasts.OnPointerUp(cardBounds.Center + new Vector2(50.0f, 0.0f));
        Assert.False(swipeCard.Closed);
        Assert.False(swipeCard.SwipeSpring.IsSettled);

        toasts.UpdateTree(STEP);
        Assert.InRange(swipeCard.SwipeOffset, 0.1f, 49.9f);

        for (int i = 0; i < 180 && !swipeCard.SwipeSpring.IsSettled; i++)
            toasts.UpdateTree(STEP);
        Assert.True(swipeCard.SwipeSpring.IsSettled);
        Assert.Equal(0.0f, swipeCard.SwipeOffset);

        // MotionSpeed <= 0 snaps back instantaneously.
        host.AnimationSpeed = 0.0f;
        toasts.OnPointerDown(cardBounds.Center);
        toasts.OnPointerDrag(cardBounds.Center + new Vector2(40.0f, 0.0f));
        Assert.Equal(40.0f, swipeCard.SwipeOffset, 4);
        toasts.OnPointerUp(cardBounds.Center + new Vector2(40.0f, 0.0f));
        toasts.UpdateTree(STEP);
        Assert.False(swipeCard.Closed);
        Assert.Equal(0.0f, swipeCard.SwipeOffset);
        Assert.True(swipeCard.SwipeSpring.IsSettled);

        // Dragging >= 88px right dismisses the card and triggers Alignment haptics.
        host.AnimationSpeed = 1.0f;
        var haptics = new RecordingHaptics();
        using (PlatformHaptics.UseForTesting(haptics))
        {
            toasts.OnPointerDown(cardBounds.Center);
            toasts.OnPointerDrag(cardBounds.Center + new Vector2(92.0f, 0.0f));
            Assert.Equal(92.0f, swipeCard.SwipeOffset, 4);
            Assert.Single(haptics.Patterns);
            toasts.OnPointerDrag(cardBounds.Center + new Vector2(100.0f, 0.0f));
            Assert.Single(haptics.Patterns);

            // Painting while swiped exercises the drag alpha fade and offset path cleanly.
            var draw = new UIDrawList();
            draw.Begin(skin, dt: STEP, clock: 1.0f);
            mod.Paint(draw);
            draw.End();

            toasts.OnPointerUp(cardBounds.Center + new Vector2(92.0f, 0.0f));
            Assert.True(swipeCard.Closed);
            Assert.Single(haptics.Patterns);
            Assert.Equal(HapticPattern.Alignment, haptics.Patterns[0]);

            // A second drag sends its pulse before the cancellation dismisses the card.
            UINotification cancelCard = toasts.Show("Cancel dismiss");
            mod.Root.MeasureTree(skin);
            mod.Root.ArrangeTree(UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600)));
            toasts.UpdateTree(STEP);
            UIRect cancelBounds = toasts.CardBoundsOf(cancelCard);

            toasts.OnPointerDown(cancelBounds.Center);
            toasts.OnPointerDrag(cancelBounds.Center + new Vector2(88.0f, 0.0f));
            Assert.Equal(2, haptics.Patterns.Count);
            toasts.OnPointerCancel();
            Assert.True(cancelCard.Closed);
            Assert.Equal(2, haptics.Patterns.Count);
            Assert.Equal(HapticPattern.Alignment, haptics.Patterns[1]);
        }
    }

    [Fact]
    public void UIDockMagnifier_ScaleForDistance_respects_cosine_bell_bounds()
    {
        // Peak at center, half-boost at half radius, symmetric for negative distances.
        Assert.Equal(1.24f, UIDockMagnifier.ScaleForDistance(0.0f), 5);
        Assert.Equal(1.12f, UIDockMagnifier.ScaleForDistance(34.0f), 5);
        Assert.Equal(1.12f, UIDockMagnifier.ScaleForDistance(-34.0f), 5);

        // Strictly decreasing across [0, radius].
        float at10 = UIDockMagnifier.ScaleForDistance(10.0f);
        float at34 = UIDockMagnifier.ScaleForDistance(34.0f);
        float at60 = UIDockMagnifier.ScaleForDistance(60.0f);
        Assert.True(at10 > at34 && at34 > at60 && at60 > 1.0f);

        // At and beyond radius returns exactly 1.0f.
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(68.0f));
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(-68.0f));
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(120.0f));

        // Non-positive radius/boost or NaN safely returns 1.0f.
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(0.0f, radiusPx: 0.0f));
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(0.0f, radiusPx: -10.0f));
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(0.0f, maxBoost: 0.0f));
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(0.0f, maxBoost: -0.2f));
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(float.NaN));

        // Custom radius and boost.
        Assert.Equal(1.5f, UIDockMagnifier.ScaleForDistance(0.0f, radiusPx: 100.0f, maxBoost: 0.5f), 5);
        Assert.Equal(1.25f, UIDockMagnifier.ScaleForDistance(50.0f, radiusPx: 100.0f, maxBoost: 0.5f), 5);
        Assert.Equal(1.0f, UIDockMagnifier.ScaleForDistance(100.0f, radiusPx: 100.0f, maxBoost: 0.5f));
    }

    [Fact]
    public void MenuPanel_glass_highlight_uses_vibrancy_accent_capsule_and_preserves_destructive_wash()
    {
        var darkSkin = new UISkin(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));
        darkSkin.Palette.Panel = new Vector4(0.10f, 0.12f, 0.17f, 1.0f);
        darkSkin.Palette.Text = new Vector4(0.92f, 0.94f, 0.98f, 1.0f);
        Assert.True(darkSkin.Palette.IsDark);

        var menu = new Menu("actions");
        menu.Add("Open", () => { });
        menu.Add("Delete", () => { }, destructive: true);
        var panel = new MenuPanel(menu, darkSkin, 0.0f, MenuPlacement.AtPoint, new UIRect(Vector2.Zero, Vector2.Zero), new UIRect(new Vector2(-500), new Vector2(500)));

        UIRect openBounds = panel.ItemBounds(darkSkin, 0);
        UIRect deleteBounds = panel.ItemBounds(darkSkin, 1);

        var list = new UIDrawList();
        for (int clock = 1; clock <= 2; clock++)
        {
            list.Begin(darkSkin, dt: STEP, clock: clock);
            panel.Paint(list, openBounds.Center, UIGlass.Frosted);
            list.End();
        }

        uint expectedFill = SpriteItem.PackColor(darkSkin.AccentColor with { W = 0.26f });
        uint expectedRim = SpriteItem.PackColor(darkSkin.AccentColor with { W = 0.36f });
        var glassItems = list.Items.ToArray();
        Assert.Contains(glassItems, item => item.Color == expectedFill);
        Assert.Contains(glassItems, item => item.Color == expectedRim);

        // Destructive item in a glass menu keeps danger wash rather than accent capsule.
        list.Begin(darkSkin, dt: STEP, clock: 3.0f);
        panel.Paint(list, deleteBounds.Center, UIGlass.Frosted);
        list.End();
        var destructiveItems = list.Items.ToArray();
        Assert.DoesNotContain(destructiveItems, item => item.Color == expectedFill);
        Assert.DoesNotContain(destructiveItems, item => item.Color == expectedRim);
        Assert.Equal(glassItems.Length, destructiveItems.Length);
    }

    public void Dispose()
    {
        UIChooser.OnQuickLook = savedQuickLook;
        UIChooser.OnInlineEvaluate = savedInlineEvaluate;
        compositor.RemoveModule(module);
        UIDrawList.Motion = savedMotion;
    }
}
