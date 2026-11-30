using System.Diagnostics;
using System.Numerics;

using Horizon.Input;
using Horizon.UI;
using Horizon.UI.Components;

namespace Horizon.Tests.Platform;

public sealed class MacGesturesTests
{
    [Fact]
    public void Force_click_fires_once_per_pressure_stage_crossing_and_look_up_has_the_same_edge()
    {
        using var input = new InputManager();
        void Stage(int stage)
        {
            input.Post(new InputEvent { Kind = InputEventKind.Pressure, PressureStage = stage, Pressure = 0.8f });
            input.UpdateState(0);
        }

        Stage(1);
        Assert.False(input.Mouse.ForceClicked);
        Vector2 pressedAt = new(40, 80);
        input.Post(new InputEvent
        {
            Kind = InputEventKind.Pressure, PressureStage = 2, Pressure = 0.8f,
            HasGesturePosition = true, Position = pressedAt
        });
        input.UpdateState(0);
        Assert.True(input.Mouse.ForceClicked);
        Assert.Equal(pressedAt, input.Mouse.Position);
        Stage(2);
        Assert.False(input.Mouse.ForceClicked);
        Stage(1);
        Stage(2);
        Assert.True(input.Mouse.ForceClicked);
        Stage(0);
        Assert.False(input.Mouse.ForceClicked);

        Vector2 at = new(150, 75);
        input.Post(new InputEvent { Kind = InputEventKind.ForceClick, HasGesturePosition = true, Position = at });
        input.UpdateState(0);
        Assert.True(input.Mouse.ForceClicked);
        Assert.Equal(at, input.Mouse.Position);
        Assert.Equal(0, input.Mouse.PressureStage);
        input.UpdateState(0);
        Assert.False(input.Mouse.ForceClicked);
    }

    [Fact]
    public void A_scripted_pointer_snapshot_remains_valid_for_the_next_input_pass_only()
    {
        Assert.True(InputManager.ScriptedHapticGesture(10, 10));
        Assert.True(InputManager.ScriptedHapticGesture(10, 11));
        Assert.False(InputManager.ScriptedHapticGesture(10, 12));
        Assert.False(InputManager.ScriptedHapticGesture(long.MinValue, 0));
    }

    [Fact]
    public void Recent_trackpad_gestures_have_a_bounded_haptic_window()
    {
        long at = Stopwatch.Frequency;
        Assert.False(InputManager.RecentTrackpadGesture(0, at));
        Assert.True(InputManager.RecentTrackpadGesture(at, at + Stopwatch.Frequency / 10));
        Assert.False(InputManager.RecentTrackpadGesture(at, at + Stopwatch.Frequency / 10 + 1));
    }

    [Fact]
    public void Native_momentum_arriving_inside_the_fallback_window_takes_over_until_a_new_touch()
    {
        var mouse = new Mouse();
        long releasedAt = Stopwatch.Frequency;
        long uiLiftedAt = releasedAt + Stopwatch.Frequency / 100;
        Assert.Equal(uiLiftedAt, PreciseScroll.FallbackGlideAt(uiLiftedAt, waitForNative: false));
        long deadline = PreciseScroll.FallbackGlideAt(uiLiftedAt, waitForNative: true);
        Assert.True((deadline - uiLiftedAt) * 1000 >= Stopwatch.Frequency * 30);

        mouse.HearScroll(-3, precise: true, phase: PreciseScroll.PhaseOf(1, 0));
        mouse.HearScroll(-2, precise: true, phase: PreciseScroll.PhaseOf(4, 0));
        mouse.HearScroll(0, precise: true, phase: PreciseScroll.PhaseOf(8, 0), timestamp: releasedAt);
        mouse.Update();
        Assert.Equal(releasedAt, mouse.WindowScrollReleasedAt);
        Assert.False(mouse.WindowNativeGlideObserved);

        mouse.HearScroll(-2, precise: true, phase: PreciseScroll.PhaseOf(0, 1));
        mouse.Update();
        Assert.Equal(-2, mouse.WindowScroll);
        Assert.True(mouse.WindowNativeGlideObserved);
        Assert.True(mouse.WindowScrollGliding);

        mouse.HearScroll(-1, precise: true, phase: PreciseScroll.PhaseOf(0, 4));
        mouse.HearScroll(0, precise: true, phase: PreciseScroll.PhaseOf(32, 4));
        mouse.HearScroll(-1, precise: true, phase: PreciseScroll.PhaseOf(0, 4));
        mouse.Update();
        Assert.Equal(0, mouse.WindowScroll);
        Assert.True(mouse.WindowScrollInterrupted);
        Assert.False(mouse.WindowNativeGlideObserved);
        Assert.False(mouse.WindowScrollGliding);

        mouse.HearScroll(-4, precise: true, phase: PreciseScroll.PhaseOf(1, 0));
        mouse.HearScroll(0, precise: true, phase: PreciseScroll.PhaseOf(8, 0));
        mouse.HearScroll(-1, precise: true, phase: PreciseScroll.PhaseOf(0, 1));
        mouse.HearScroll(0, precise: true, phase: PreciseScroll.PhaseOf(0, 8));
        mouse.Update();
        Assert.True(mouse.WindowNativeGlideObserved);
        Assert.True(mouse.WindowNativeGlideEnded);
        Assert.Equal(-5, mouse.WindowScroll);
    }

    [Fact]
    public void Pen_samples_reach_mouse_state_and_cancel_clears_them()
    {
        using var input = new InputManager();
        var pen = InputEvent.Pointer(InputEventKind.PointerDown, Vector2.One, PointerKind.Pen, 1) with
        {
            PenTilt = new Vector2(-30, 45), PenEraser = true, Pressure = 0.75f
        };
        input.Post(pen);
        input.UpdateState(0);
        Assert.Equal(pen.PenTilt, input.Mouse.PenTilt);
        Assert.True(input.Mouse.PenEraser);
        Assert.Equal(0.75f, input.Mouse.PenPressure);
        Assert.True(input.HapticGestureActive());

        input.Post(pen with { Kind = InputEventKind.PointerCancel });
        input.UpdateState(0);
        Assert.Equal(Vector2.Zero, input.Mouse.PenTilt);
        Assert.False(input.Mouse.PenEraser);
        Assert.Equal(0, input.Mouse.PenPressure);
        Assert.False(input.HapticGestureActive());
    }

    [Fact]
    public void Wheel_pages_use_each_receiving_controls_width_or_height_without_scroll_speed_scaling()
    {
        var control = new PageProbe();
        control.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(600, 240)));

        Assert.Same(control, UICompositor.GiveWheel(control, null, -2, scrollSpeed: 3, page: true));
        Assert.Equal(-480, control.Points);
        Assert.Same(control, UICompositor.GiveWheelX(control, null, 0.5f, scrollSpeed: 3, page: true));
        Assert.Equal(300, control.Points);
        Assert.False(UIWheel.Precise);
    }

    private sealed class PageProbe : UIComponent
    {
        public float Points { get; private set; }
        protected internal override bool UsesScrollSpeed => true;
        protected internal override bool OnScroll(float delta)
        {
            Assert.True(PreciseWheel);
            Points = delta * UIWheel.NotchUnits;
            return true;
        }

        protected internal override bool OnScrollX(float delta) => OnScroll(delta);
    }
}
