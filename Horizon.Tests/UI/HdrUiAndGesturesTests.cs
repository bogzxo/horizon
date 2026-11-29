using System.Numerics;

using Horizon.Platform;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

/// <summary>
/// Headless unit tests for Wave 2A UI controls and input wiring: wide-gamut/HDR <see cref="ColorPicker"/>
/// intensity multiplier and gamut classification, trackpad gesture dispatch (<see cref="UIComponent.OnForceClick"/>,
/// <see cref="UIComponent.OnRotate"/>, <see cref="UIComponent.OnSwipe"/>), and <see cref="TitleBar"/> macOS
/// native proxy file-drag handoff.
/// </summary>
[Collection("UI focus restoration")]
public sealed class HdrUiAndGesturesTests
{
    private static readonly UISkin Skin = new(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));

    [Fact]
    public void ColorPicker_SdrStaysCompactAtUnityIntensity_AndHdrExpandsWithIntensityAndGamutReadout()
    {
        var picker = new ColorPicker
        {
            Size = new Vector2(360.0f, 230.0f),
            Color = new Vector4(0.5f, 0.5f, 0.5f, 1.0f)
        };
        picker.MeasureTree(Skin);
        picker.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(360.0f, 230.0f)));

        Assert.Equal(1.0f, picker.Intensity);
        Assert.Equal("sRGB", picker.GamutLabel);
        Assert.True(picker.IntensityBounds.IsEmpty);

        // Wide-gamut (negative scRGB channel or Display-P3 screen) classifies as P3
        Assert.Equal("P3", ColorPicker.ClassifyGamut(new Vector4(-0.05f, 0.96f, 0.02f, 1.0f)));
        Assert.Equal("P3", ColorPicker.ClassifyGamut(new Vector4(0.2f, 0.8f, 0.3f, 1.0f), DisplayColorGamut.DisplayP3));

        // Assigning an HDR color automatically expands intensity slider and preserves RGB > 1.0
        picker.Color = new Vector4(2.4f, 0.8f, 0.2f, 0.9f);
        picker.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(360.0f, 230.0f)));

        Assert.InRange(picker.Intensity, 2.39f, 2.41f);
        Assert.Equal("HDR", picker.GamutLabel);
        Assert.False(picker.IntensityBounds.IsEmpty);
        Assert.InRange(picker.Color.X, 2.35f, 2.45f);
        Assert.InRange(picker.Color.Y, 0.75f, 0.85f);
        Assert.InRange(picker.Color.Z, 0.15f, 0.25f);
        Assert.Equal(0.9f, picker.Color.W, precision: 2);

        // Dragging intensity slider to right edge sets 4.0x intensity
        int changes = 0;
        picker.OnChanged = _ => changes++;
        Vector2 maxIntensity = picker.IntensityBounds.Min + picker.IntensityBounds.Size * new Vector2(1.0f, 0.5f);
        picker.OnPointerDown(maxIntensity);
        picker.OnPointerUp(maxIntensity);

        Assert.Equal(4.0f, picker.Intensity, precision: 2);
        Assert.True(picker.Color.X > 3.9f);
        Assert.True(changes >= 1);

        // Painting both SDR and HDR states completes cleanly into a draw list
        var list = new UIDrawList();
        list.Begin(Skin, 1, 1.0f / 60.0f, 0.016f);
        picker.PaintTree(list);
        list.End();
        Assert.True(list.Items.Length > 0);
    }

    [Fact]
    public void UICompositor_DispatchGestures_BubblesForceClickRotateAndSwipe_AndStopsAtActivePopup()
    {
        var root = new GestureReceiver { HandleForce = false, HandleRotate = true, HandleSwipe = false };
        var popup = new GestureReceiver { HandleForce = false, HandleRotate = false, HandleSwipe = true };
        var leaf = new GestureReceiver { HandleForce = true, HandleRotate = false, HandleSwipe = false };

        root.Add(popup);
        popup.Add(leaf);

        Vector2 pt = new(120.0f, 80.0f);

        // Without activePopup: leaf takes force click, popup takes swipe, root takes rotate
        bool taken = UICompositor.DispatchGestures(
            leaf,
            activePopup: null,
            localPoint: pt,
            magnify: 0.0f,
            smartMagnify: false,
            forceClicked: true,
            rotationDegrees: 15.0f,
            swipeDirection: -1);

        Assert.True(taken);
        Assert.Equal(1, leaf.ForceCount);
        Assert.Equal(pt, leaf.LastPoint);
        Assert.Equal(1, popup.SwipeCount);
        Assert.Equal(-1, popup.LastSwipe);
        Assert.Equal(1, root.RotateCount);
        Assert.Equal(15.0f, root.LastRotate);

        // With activePopup == popup: bubbling stops at popup so root does NOT receive rotate
        root.RotateCount = 0;
        popup.SwipeCount = 0;
        leaf.ForceCount = 0;

        bool blocked = UICompositor.DispatchGestures(
            leaf,
            activePopup: popup,
            localPoint: pt,
            magnify: 0.0f,
            smartMagnify: false,
            forceClicked: false,
            rotationDegrees: -22.5f,
            swipeDirection: 1);

        Assert.True(blocked);
        Assert.Equal(1, popup.SwipeCount);
        Assert.Equal(1, popup.LastSwipe);
        Assert.Equal(0, root.RotateCount);
    }

    [Fact]
    public void TitleBar_ProxyDrag_HandsOffToPlatformMacServicesAndCancelsInternalDragWhenAccepted()
    {
        var macServices = new FakeMacServices { AcceptFileDrag = true };
        using var scope = PlatformMacServices.UseForTesting(macServices);

        var bar = new TitleBar
        {
            Title = "Program.cs",
            ProxyIcon = "file-code",
            RepresentedFile = "/tmp/Program.cs",
            WindowButtons = false
        };

        var panel = new Panel { Size = new Vector2(800.0f, 600.0f) };
        panel.Add(bar);
        panel.MeasureTree(Skin);
        panel.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(800.0f, 600.0f)));
        bar.ArrangeTree(new UIRect(new Vector2(0.0f, 568.0f), new Vector2(800.0f, 600.0f)));

        int internalDrags = 0;
        int internalDrops = 0;
        int internalCancels = 0;
        bar.OnProxyDrag = (_, _) => internalDrags++;
        bar.OnProxyDrop = (_, _) => internalDrops++;
        bar.OnProxyDragCancel = () => internalCancels++;

        // Paint once so ProxyBounds is computed
        var list = new UIDrawList();
        list.Begin(Skin, 1, 1.0f / 60.0f, 0.016f);
        bar.PaintTree(list);
        list.End();
        Assert.False(bar.ProxyBounds.IsEmpty);

        Vector2 start = bar.ProxyBounds.Center;
        bar.OnPointerDown(start);

        // Dragging downward into the window stays an internal drag (for dock/split drop zones)
        bar.OnPointerDrag(start + new Vector2(0.0f, -24.0f));
        Assert.Equal(1, internalDrags);
        Assert.Empty(macServices.DraggedPaths);

        // Dragging past the top outer edge triggers PlatformMacServices.BeginFileDrag and cancels internal drag
        bar.OnPointerDrag(new Vector2(start.X, bar.Bounds.Max.Y + 8.0f));
        Assert.Equal(["/tmp/Program.cs"], macServices.DraggedPaths);
        Assert.Equal(1, internalCancels);

        // Subsequent pointer up should not fire OnProxyDrop since internal drag was cancelled
        bar.OnPointerUp(new Vector2(start.X, bar.Bounds.Max.Y + 8.0f));
        Assert.Equal(0, internalDrops);

        // When BeginFileDrag returns false (non-Mac or rejected), internal drag continues normally
        macServices.AcceptFileDrag = false;
        macServices.DraggedPaths.Clear();
        bar.OnPointerDown(start);
        bar.OnPointerDrag(new Vector2(start.X, bar.Bounds.Max.Y + 8.0f));
        bar.OnPointerUp(new Vector2(start.X, bar.Bounds.Max.Y + 8.0f));
        Assert.Equal(["/tmp/Program.cs"], macServices.DraggedPaths);
        Assert.Equal(2, internalDrags);
        Assert.Equal(1, internalDrops);
    }

    private sealed class GestureReceiver : UIComponent
    {
        public bool HandleForce;
        public bool HandleRotate;
        public bool HandleSwipe;

        public int ForceCount;
        public int RotateCount;
        public int SwipeCount;
        public float LastRotate;
        public int LastSwipe;
        public Vector2 LastPoint;

        public override bool OnForceClick(Vector2 point)
        {
            if (!HandleForce)
                return false;
            ForceCount++;
            LastPoint = point;
            return true;
        }

        public override bool OnRotate(float degrees, Vector2 point)
        {
            if (!HandleRotate)
                return false;
            RotateCount++;
            LastRotate = degrees;
            LastPoint = point;
            return true;
        }

        public override bool OnSwipe(int direction, Vector2 point)
        {
            if (!HandleSwipe)
                return false;
            SwipeCount++;
            LastSwipe = direction;
            LastPoint = point;
            return true;
        }

        protected override void Paint(UIDrawList list) { }
    }

    private sealed class FakeMacServices : IPlatformMacServices
    {
        public bool IsSupported => true;
        public bool AcceptFileDrag { get; set; }
        public List<string> DraggedPaths { get; } = [];

        public void NoteRecentDocument(string path) { }
        public bool BeginFileDrag(string path)
        {
            DraggedPaths.Add(path);
            return AcceptFileDrag;
        }
        public void UpdateStatusItem(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions) { }
        public void ShowSharePicker(string? filePath, string? text, float windowX, float windowY) { }
        public void OpenColorPanel(Vector4 initialRgba) { }
        public IDisposable? BeginBackgroundActivity(string reason) => null;

        public event Action<string>? StatusItemAction { add { } remove { } }
        public event Action<Vector4>? ColorPanelChanged { add { } remove { } }
        public event Action<string, string>? ServiceInvoked { add { } remove { } }
        public event Action<string>? ContinuityImageReceived { add { } remove { } }
    }
}
