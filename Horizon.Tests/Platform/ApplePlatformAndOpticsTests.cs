using System.Drawing;
using System.Numerics;

using Horizon.Audio;
using Horizon.Core;
using Horizon.Platform;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

[CollectionDefinition("PlatformHaptics", DisableParallelization = true)]
public sealed class PlatformHapticsCollection { }

/// <summary>
/// Unit tests covering <see cref="PlatformHaptics"/> rate limiting,
/// <see cref="WindowManager"/> document proxy/edited deduplication, <see cref="IPlatformAttention.SetDockMenu"/>
/// default safety, and <c>glass.slang</c> rim optics and uniform layout invariants.
/// </summary>
[Collection("PlatformHaptics")]
public sealed class ApplePlatformAndOpticsTests
{
    private static readonly WindowManagerConfiguration Config = WindowManagerConfiguration.Default1600x900;

    [Fact]
    public void PlatformHaptics_is_safe_noop_when_null_and_UseForTesting_restores_previous()
    {
        Assert.Equal(0, (int)HapticPattern.Generic);
        Assert.Equal(1, (int)HapticPattern.Alignment);
        Assert.Equal(2, (int)HapticPattern.LevelChange);

        IPlatformHaptics? original = PlatformHaptics.Current;
        var first = new RecordingHaptics();
        var second = new RecordingHaptics();

        using (PlatformHaptics.UseForTesting(null))
        {
            Assert.Null(PlatformHaptics.Current);
            PlatformHaptics.Perform(HapticPattern.Generic);
            PlatformHaptics.Perform(HapticPattern.Alignment);
            PlatformHaptics.Perform(HapticPattern.LevelChange);

            using (var outerScope = PlatformHaptics.UseForTesting(first))
            {
                Assert.Same(first, PlatformHaptics.Current);
                PlatformHaptics.Perform(HapticPattern.Alignment);
                Assert.Equal([HapticPattern.Alignment], first.Patterns);

                using (PlatformHaptics.UseForTesting(second))
                {
                    Assert.Same(second, PlatformHaptics.Current);
                    PlatformHaptics.Perform(HapticPattern.LevelChange);
                    Assert.Equal([HapticPattern.LevelChange], second.Patterns);
                }

                Assert.Same(first, PlatformHaptics.Current);
                PlatformHaptics.Perform(HapticPattern.Generic);
                Assert.Equal([HapticPattern.Alignment, HapticPattern.Generic], first.Patterns);

                // Double dispose must be idempotent and restore null cleanly.
                outerScope.Dispose();
                Assert.Null(PlatformHaptics.Current);
            }

            Assert.Null(PlatformHaptics.Current);
        }

        Assert.Same(original, PlatformHaptics.Current);
    }

    [Fact]
    public void Discrete_haptics_respect_policy_and_share_the_rate_limit_with_gestures()
    {
        var provider = new RecordingHaptics();
        bool gesture = false;
        long tick = 0;
        using var scope = PlatformHaptics.UseForTesting(provider, HapticPolicy.Snaps,
            testGestureActive: () => gesture, testClock: () => tick, testIntervalTicks: 50);

        PlatformHaptics.Perform(HapticPattern.LevelChange);
        PlatformHaptics.PerformDiscrete(HapticPattern.Generic);
        Assert.Empty(provider.Patterns);

        PlatformHaptics.PerformDiscrete(HapticPattern.LevelChange);
        gesture = true;
        PlatformHaptics.Perform(HapticPattern.LevelChange);
        Assert.Equal([HapticPattern.LevelChange], provider.Patterns);

        tick = 50;
        PlatformHaptics.Policy = HapticPolicy.Off;
        PlatformHaptics.PerformDiscrete(HapticPattern.LevelChange);
        Assert.Equal(1, PlatformHaptics.PerformedTotal);
    }

    [Fact]
    public void WindowManager_deduplicates_SetRepresentedFile_and_SetDocumentEdited()
    {
        var window = new RecordingPlatformWindow();
        var host = new FakeWindowHost(window);
        using var manager = new WindowManager(Config, host);

        // Initial null/empty path and false edited state match defaults and must not forward.
        manager.SetRepresentedFile(null);
        manager.SetRepresentedFile(string.Empty);
        manager.SetDocumentEdited(false);
        Assert.Empty(window.RepresentedFiles);
        Assert.Empty(window.DocumentEditedStates);

        // Setting a path forwards once; repeating the exact path short-circuits.
        manager.SetRepresentedFile("/Users/dev/project/main.cs");
        manager.SetRepresentedFile("/Users/dev/project/main.cs");
        Assert.Equal(["/Users/dev/project/main.cs"], window.RepresentedFiles);

        // Changing path forwards once; clearing via empty string normalizes to null and deduplicates against null.
        manager.SetRepresentedFile("/Users/dev/project/other.cs");
        manager.SetRepresentedFile(string.Empty);
        manager.SetRepresentedFile(null);
        Assert.Equal(["/Users/dev/project/main.cs", "/Users/dev/project/other.cs", null], window.RepresentedFiles);

        // Document edited state forwards only on transitions.
        manager.SetDocumentEdited(true);
        manager.SetDocumentEdited(true);
        manager.SetDocumentEdited(false);
        manager.SetDocumentEdited(false);
        manager.SetDocumentEdited(true);
        Assert.Equal([true, false, true], window.DocumentEditedStates);
    }

    [Fact]
    public void WindowManager_without_window_and_default_interface_methods_are_safe_noops()
    {
        var windowlessHost = new HostTests.FakeHost();
        using var manager = new WindowManager(Config, windowlessHost);
        manager.SetRepresentedFile("/tmp/file.txt");
        manager.SetDocumentEdited(true);

        IPlatformWindow minimalWindow = new MinimalPlatformWindow();
        minimalWindow.SetRepresentedFile("/tmp/file.txt");
        minimalWindow.SetDocumentEdited(true);

        IPlatformAttention minimalAttention = new MinimalAttention();
        minimalAttention.SetDockMenu(null);
        minimalAttention.SetDockMenu([new PlatformMenuItem { Label = "New Window", Picked = static () => { } }]);
    }

    [Fact]
    public void Glass_shader_declares_uPointer_at_offset_104_and_computes_rim_optics()
    {
        string shaderPath = Path.Combine(AppContext.BaseDirectory, "shaders", "post", "glass.slang");
        Assert.True(File.Exists(shaderPath), $"Expected glass shader at {shaderPath}");

        string source = File.ReadAllText(shaderPath);
        Assert.DoesNotContain("uPad", source, StringComparison.Ordinal);
        Assert.Contains("float2 uPointer;", source, StringComparison.Ordinal);
        Assert.Contains("104:", source, StringComparison.Ordinal);
        Assert.Contains("float  uHeadroom;", source, StringComparison.Ordinal);
        Assert.Contains("128 bytes", source, StringComparison.Ordinal);
        Assert.Contains("params.uPointer", source, StringComparison.Ordinal);
        Assert.Contains("isLight", source, StringComparison.Ordinal);
        Assert.Contains("meniscus", source, StringComparison.Ordinal);
        Assert.Contains("rimSharp", source, StringComparison.Ordinal);
        Assert.Contains("rimWide", source, StringComparison.Ordinal);
        Assert.Contains("rimBand", source, StringComparison.Ordinal);
        Assert.Contains("domeSpec", source, StringComparison.Ordinal);
        Assert.Contains("caustic", source, StringComparison.Ordinal);
        Assert.Contains("rimCool", source, StringComparison.Ordinal);
        Assert.Contains("ptrGlint", source, StringComparison.Ordinal);
        Assert.Contains("float3(1.03, 1.00, 0.96)", source, StringComparison.Ordinal);
        Assert.Contains("float3(0.64, 0.85, 1.00)", source, StringComparison.Ordinal);
    }

    private sealed class RecordingHaptics : IPlatformHaptics
    {
        public List<HapticPattern> Patterns { get; } = [];
        public void Perform(HapticPattern pattern) => Patterns.Add(pattern);
    }

    private sealed class MinimalAttention : IPlatformAttention
    {
        public void RequestAttention(bool critical) { }
        public void SetBadge(string? label) { }
    }

    private class MinimalPlatformWindow : IPlatformWindow
    {
        public void SetTitle(string title) { }
        public bool IsMaximized => false;
        public void Minimize() { }
        public void ToggleMaximized() { }
        public void BeginMove() { }
        public void BeginResize(WindowEdges edges) { }
        public RectangleF MaximizeButton { get; set; }
        public void SetDragArea(RectangleF bar, ReadOnlySpan<RectangleF> holes) { }
        public void SetCornerRadius(float radius) { }
        public int RegisterHotKey(string shortcut) => -1;
        public void UnregisterHotKey(int id) { }
        public bool TakeHotKey(int id) => false;
        public bool IsDropped => false;
        public void Drop(bool down, float share, float seconds) { }
        public void BringToFront() { }
        public void Show() { }
        public void ApplyDisplay(DisplaySettings settings) { }
    }

    private sealed class RecordingPlatformWindow : MinimalPlatformWindow, IPlatformWindow
    {
        public List<string?> RepresentedFiles { get; } = [];
        public List<bool> DocumentEditedStates { get; } = [];

        public void SetRepresentedFile(string? path) => RepresentedFiles.Add(path);
        public void SetDocumentEdited(bool edited) => DocumentEditedStates.Add(edited);
    }

    private sealed class FakeWindowHost(IPlatformWindow window) : IPlatformHost
    {
        private readonly PlatformDispatcher dispatcher = new(() => { });
        private readonly HostTests.FakeInput input = new();

        public PlatformFeatures Features => PlatformFeatures.Window;
        public IPlatformWindow? Window => window;
        public IPlatformSurfaceAhead? SurfaceAhead => null;
        public IPlatformSurface Surface => throw new InvalidOperationException("No surface in a test.");
        public IPlatformInput Input => input;
        public PlatformState State { get; } = new(PlatformDisplay.Of(new Vector2(800, 600)), Focused: true, Minimized: false);
        public IAudioOutput? CreateAudioOutput() => null;
        public void Attach(IPlatformEvents events) { }
        public void Initialize() => dispatcher.BindToCurrentThread();
        public bool IsPlatformThread => dispatcher.IsPlatformThread;
        public void Post(Action work) => dispatcher.Post(work);
        public void Invoke(Action work) => dispatcher.Invoke(work);
        public void Wake() { }
        public void RequestClose() { }
        public void Dispose() { }
    }
}
