using System.Drawing;
using System.Runtime.InteropServices;

using Horizon.Core;
using Horizon.Input;
using Horizon.Platform;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

[CollectionDefinition("PlatformSharedTypes", DisableParallelization = true)]
public sealed class PlatformSharedTypesCollection { }

/// <summary>
/// The shared platform types both native plans build on: display timing, the haptics gate, the notification
/// additions, the clipboard delegates, the thermal override and the Objective-C value layouts.
/// </summary>
[Collection("PlatformSharedTypes")]
public sealed class PlatformSharedTypesTests
{
    [Fact]
    public void DisplayTimingInfo_Unknown_is_zero_and_not_known()
    {
        Assert.Equal(new DisplayTimingInfo(0.0, 0.0, false), DisplayTimingInfo.Unknown);
        Assert.False(DisplayTimingInfo.Unknown.IsKnown);
        Assert.True(new DisplayTimingInfo(120.0, 24.0, VariableRefresh: true).IsKnown);
    }

    [Fact]
    public void IPlatformWindow_and_IPlatformEvents_additions_default_to_nothing()
    {
        IPlatformWindow window = new BareWindow();
        Assert.Equal(DisplayTimingInfo.Unknown, window.TimingInfo);
        Assert.False(window.HasVsyncSignal);
        Assert.False(window.WaitForVsync(16, out long target));
        Assert.Equal(0, target);
        window.SetPreferredFrameRate(30.0);
        window.SetFrameAppearance(new PlatformFrameAppearance(Dark: true, Border: (0.2f, 0.4f, 0.8f)));

        IPlatformEvents events = new BareEvents();
        events.DisplayTimingChanged(new DisplayTimingInfo(60.0, 60.0, false));
        events.OcclusionChanged(true);
    }

    [Fact]
    public void WindowManager_publishes_DisplayTiming_once_per_change()
    {
        DisplayTimingInfo before = WindowManager.DisplayTiming;
        var seen = new List<DisplayTimingInfo>();
        Action<DisplayTimingInfo> handler = seen.Add;
        Action<DisplayTimingInfo> thrower = _ => throw new InvalidOperationException("subscriber failure");
        WindowManager.DisplayTimingChanged += thrower;
        WindowManager.DisplayTimingChanged += handler;
        try
        {
            var promotion = new DisplayTimingInfo(120.0, 10.0, VariableRefresh: true);
            WindowManager.PublishDisplayTiming(promotion);
            WindowManager.PublishDisplayTiming(promotion);
            Assert.Equal(promotion, WindowManager.DisplayTiming);

            var fixedRate = new DisplayTimingInfo(60.0, 60.0, VariableRefresh: false);
            WindowManager.PublishDisplayTiming(fixedRate);

            Assert.Equal([promotion, fixedRate], seen);
        }
        finally
        {
            WindowManager.DisplayTimingChanged -= thrower;
            WindowManager.DisplayTimingChanged -= handler;
            WindowManager.PublishDisplayTiming(before);
        }
    }

    [Fact]
    public void Haptics_policy_lets_through_what_it_names()
    {
        Assert.False(PlatformHaptics.IsAllowed(HapticPattern.Generic, HapticPolicy.Off));
        Assert.False(PlatformHaptics.IsAllowed(HapticPattern.Alignment, HapticPolicy.Off));
        Assert.False(PlatformHaptics.IsAllowed(HapticPattern.Generic, HapticPolicy.Snaps));
        Assert.True(PlatformHaptics.IsAllowed(HapticPattern.Alignment, HapticPolicy.Snaps));
        Assert.True(PlatformHaptics.IsAllowed(HapticPattern.LevelChange, HapticPolicy.Snaps));
        Assert.True(PlatformHaptics.IsAllowed(HapticPattern.Generic, HapticPolicy.All));

        var recorder = new RecordingHaptics();
        long now = 1_000;
        foreach (HapticPolicy policy in Enum.GetValues<HapticPolicy>())
        {
            recorder.Patterns.Clear();
            using (PlatformHaptics.UseForTesting(recorder, policy, testClock: () => now, testIntervalTicks: 50))
            {
                PlatformHaptics.Perform(HapticPattern.Generic);
                PlatformHaptics.Perform(HapticPattern.Alignment);
                PlatformHaptics.Perform(HapticPattern.LevelChange);

                HapticPattern[] expected = policy switch
                {
                    HapticPolicy.Off => [],
                    HapticPolicy.Snaps => [HapticPattern.Alignment, HapticPattern.LevelChange],
                    _ => [HapticPattern.Generic, HapticPattern.Alignment, HapticPattern.LevelChange]
                };
                Assert.Equal(expected, recorder.Patterns);
                Assert.Equal(expected.Length, PlatformHaptics.PerformedTotal);
                Assert.Equal(expected.Contains(HapticPattern.Generic) ? 1 : 0, PlatformHaptics.PerformedCount(HapticPattern.Generic));
            }
        }
    }

    [Fact]
    public void Haptics_need_a_gesture_once_the_input_manager_says_whether_there_is_one()
    {
        var recorder = new RecordingHaptics();
        bool gesture = false;
        long now = 1_000;
        using (PlatformHaptics.UseForTesting(recorder, HapticPolicy.All, testGestureActive: () => gesture, testClock: () => now, testIntervalTicks: 50))
        {
            PlatformHaptics.Perform(HapticPattern.Alignment);
            Assert.Empty(recorder.Patterns);
            Assert.Equal(0, PlatformHaptics.PerformedTotal);

            gesture = true;
            PlatformHaptics.Perform(HapticPattern.Alignment);
            Assert.Equal([HapticPattern.Alignment], recorder.Patterns);
        }
    }

    [Fact]
    public void Haptics_rate_limit_is_per_pattern()
    {
        var recorder = new RecordingHaptics();
        long now = 10_000;
        using (PlatformHaptics.UseForTesting(recorder, HapticPolicy.All, testClock: () => now, testIntervalTicks: 50))
        {
            PlatformHaptics.Perform(HapticPattern.Alignment);
            now += 49;
            PlatformHaptics.Perform(HapticPattern.Alignment);
            Assert.Single(recorder.Patterns);

            // Another pattern isn't held back by the first one's interval
            PlatformHaptics.Perform(HapticPattern.LevelChange);
            Assert.Equal([HapticPattern.Alignment, HapticPattern.LevelChange], recorder.Patterns);

            now += 1;
            PlatformHaptics.Perform(HapticPattern.Alignment);
            Assert.Equal(2, PlatformHaptics.PerformedCount(HapticPattern.Alignment));
            Assert.Equal(3, PlatformHaptics.PerformedTotal);
        }
    }

    [Fact]
    public void Haptics_testing_scope_restores_policy_hook_and_counters()
    {
        HapticPolicy policy = PlatformHaptics.Policy;
        Func<bool>? gesture = PlatformHaptics.GestureActive;
        long total = PlatformHaptics.PerformedTotal;

        using (PlatformHaptics.UseForTesting(new RecordingHaptics(), HapticPolicy.Off, testGestureActive: () => true))
        {
            Assert.Equal(HapticPolicy.Off, PlatformHaptics.Policy);
            Assert.NotNull(PlatformHaptics.GestureActive);
            Assert.Equal(0, PlatformHaptics.PerformedTotal);
        }

        Assert.Equal(policy, PlatformHaptics.Policy);
        Assert.Same(gesture, PlatformHaptics.GestureActive);
        Assert.Equal(total, PlatformHaptics.PerformedTotal);
    }

    [Fact]
    public void Notification_requests_take_group_urgency_and_sound_with_defaults()
    {
        var plain = new PlatformNotificationRequest("1", "Title", "Sub", "Body");
        Assert.Equal("", plain.Group);
        Assert.Equal(NotificationUrgency.Active, plain.Urgency);
        Assert.True(plain.Sound);
        Assert.Equal(NotificationUrgency.Active, plain.EffectiveUrgency);

        var legacyTimeSensitive = plain with { TimeSensitive = true };
        Assert.Equal(NotificationUrgency.TimeSensitive, legacyTimeSensitive.EffectiveUrgency);

        var quiet = new PlatformNotificationRequest("2", "Title", "", "Body", TimeSensitive: true, Group: "workspace-a", Urgency: NotificationUrgency.Passive, Sound: false);
        Assert.Equal("workspace-a", quiet.Group);
        Assert.False(quiet.Sound);
        Assert.Equal(NotificationUrgency.Passive, quiet.EffectiveUrgency);
    }

    [Fact]
    public void Notification_permission_defaults_to_unavailable_and_forwards_to_the_provider()
    {
        using (PlatformNotifications.UseForTesting(null))
        {
            Assert.Equal(NotificationPermission.Unavailable, PlatformNotifications.Permission);
            PlatformNotifications.RequestPermission();
        }

        using (PlatformNotifications.UseForTesting(new MinimalNotifications()))
        {
            Assert.Equal(NotificationPermission.Unavailable, PlatformNotifications.Permission);
            PlatformNotifications.RequestPermission();
        }

        var asking = new AskingNotifications();
        using (PlatformNotifications.UseForTesting(asking))
        {
            Assert.Equal(NotificationPermission.NotAsked, PlatformNotifications.Permission);
            PlatformNotifications.RequestPermission();
            Assert.Equal(1, asking.Requests);
            Assert.Equal(NotificationPermission.Granted, PlatformNotifications.Permission);
        }
    }

    [Fact]
    public void ClipboardPicture_Writer_and_Files_are_safe_when_missing_or_failing()
    {
        var reader = ClipboardPicture.Reader;
        var writer = ClipboardPicture.Writer;
        var files = ClipboardPicture.Files;
        try
        {
            ClipboardPicture.Writer = null;
            ClipboardPicture.Files = null;
            Assert.False(ClipboardPicture.WritePng(new byte[] { 1, 2, 3 }));
            Assert.Empty(ClipboardPicture.ReadFiles());

            byte[]? written = null;
            ClipboardPicture.Writer = data => written = data.ToArray();
            ClipboardPicture.Files = () => ["/tmp/a.txt", "/tmp/b.txt"];
            Assert.False(ClipboardPicture.WritePng(ReadOnlyMemory<byte>.Empty));
            Assert.True(ClipboardPicture.WritePng(new byte[] { 0x89, 0x50, 0x4E, 0x47 }));
            Assert.Equal([0x89, 0x50, 0x4E, 0x47], written);
            Assert.Equal(["/tmp/a.txt", "/tmp/b.txt"], ClipboardPicture.ReadFiles());

            ClipboardPicture.Writer = _ => throw new InvalidOperationException("boom");
            ClipboardPicture.Files = () => throw new InvalidOperationException("boom");
            Assert.False(ClipboardPicture.WritePng(new byte[] { 1 }));
            Assert.Empty(ClipboardPicture.ReadFiles());
        }
        finally
        {
            ClipboardPicture.Reader = reader;
            ClipboardPicture.Writer = writer;
            ClipboardPicture.Files = files;
        }
    }

    [Theory]
    [InlineData(null, null)]
    [InlineData("", null)]
    [InlineData("0", ThermalLevel.Nominal)]
    [InlineData("1", ThermalLevel.Fair)]
    [InlineData(" 2 ", ThermalLevel.Serious)]
    [InlineData("3", ThermalLevel.Critical)]
    [InlineData("4", null)]
    [InlineData("-1", null)]
    [InlineData("critical", ThermalLevel.Critical)]
    [InlineData("hot", null)]
    public void Thermal_override_parses_levels_and_ignores_the_rest(string? value, ThermalLevel? expected)
    {
        Assert.Equal(expected, PlatformPower.ParseThermalOverride(value));
    }

    [Fact]
    public void Mac_value_structs_have_their_native_sizes()
    {
        Assert.Equal(12, Marshal.SizeOf<CAFrameRateRange>());
        Assert.Equal(IntPtr.Size * 2, Marshal.SizeOf<NSRange>());
        Assert.Equal(32, Marshal.SizeOf<MacRect>());
        Assert.True(NSRange.NotFound.IsNotFound);
        Assert.Equal((nuint)0, NSRange.NotFound.Length);
        Assert.False(new NSRange(0, 4).IsNotFound);
    }

    private sealed class RecordingHaptics : IPlatformHaptics
    {
        public List<HapticPattern> Patterns { get; } = [];
        public void Perform(HapticPattern pattern) => Patterns.Add(pattern);
    }

    private sealed class MinimalNotifications : IPlatformNotifications
    {
        public bool IsSupported => true;
        public void Post(PlatformNotificationRequest req) { }
        public void Clear(string id) { }
        public event Action<PlatformNotificationAction>? ActionInvoked { add { } remove { } }
    }

    private sealed class AskingNotifications : IPlatformNotifications
    {
        public bool IsSupported => true;
        public NotificationPermission Permission { get; private set; } = NotificationPermission.NotAsked;
        public int Requests { get; private set; }

        public void RequestPermission()
        {
            Requests++;
            Permission = NotificationPermission.Granted;
        }

        public void Post(PlatformNotificationRequest req) { }
        public void Clear(string id) { }
        public event Action<PlatformNotificationAction>? ActionInvoked { add { } remove { } }
    }

    private sealed class BareEvents : IPlatformEvents
    {
        public void DisplayChanged(PlatformDisplay display, bool resized) { }
        public void FocusChanged(bool focused) { }
        public void MinimizedChanged(bool minimized) { }
        public void InputHeard() { }
        public void EventsProcessed() { }
        public void RequestFrames() { }
        public void Wake() { }
        public bool MayClose() => true;
        public bool MayWaitForEvents => true;
        public bool Dormant => false;
    }

    private sealed class BareWindow : IPlatformWindow
    {
        public bool IsMaximized => false;
        public RectangleF MaximizeButton { get; set; }
        public bool IsDropped => false;
        public void SetTitle(string title) { }
        public void Minimize() { }
        public void ToggleMaximized() { }
        public void BeginMove() { }
        public void BeginResize(WindowEdges edges) { }
        public void SetDragArea(RectangleF bar, ReadOnlySpan<RectangleF> holes) { }
        public void SetCornerRadius(float radius) { }
        public int RegisterHotKey(string shortcut) => -1;
        public void UnregisterHotKey(int id) { }
        public bool TakeHotKey(int id) => false;
        public void Drop(bool down, float share, float seconds) { }
        public void BringToFront() { }
        public void Show() { }
        public void ApplyDisplay(DisplaySettings settings) { }
    }
}
