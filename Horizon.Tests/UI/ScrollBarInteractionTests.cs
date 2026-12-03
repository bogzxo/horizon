using System.Numerics;

using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

public sealed class ScrollBarInteractionTests
{
    private static readonly UISkin Skin = new(new UIFont(Path.GetTempPath(), "no-font-here.ttf"));

    [Fact]
    public void Wheel_over_a_scrollbar_scrolls_the_view_without_adjusting_its_slider()
    {
        var scroll = new ScrollPanel();
        var content = scroll.Add(new StackPanel { Size = new Vector2(240, 600) });
        var slider = content.Add(new Slider { Size = new Vector2(220, 30), Value = 0.5f });
        Paint(scroll, UIRect.FromCenter(Vector2.Zero, new Vector2(260, 120)));
        var target = scroll.HitTest(scroll.TrackBounds.Center);
        Assert.Same(scroll, target);
        Assert.Same(scroll, UICompositor.GiveWheel(target!, null, -1));
        scroll.UpdateTree(0.1f);
        Assert.True(scroll.Offset > 0);
        Assert.Equal(0.5f, slider.Value);
    }

    private static void Paint(UIComponent component, UIRect bounds)
    {
        component.MeasureTree(Skin);
        component.ArrangeTree(bounds);
        var list = new UIDrawList();
        list.Begin(Skin, 1, 1.0f / 60.0f, 1.0f / 60.0f);
        component.PaintTree(list);
        list.End();
    }

    [Fact]
    public void A_list_scrollbar_can_be_clicked_and_dragged()
    {
        var list = new ListBox { Rows = 4, Items = [.. Enumerable.Range(0, 30).Select(i => $"item {i}")] };
        Paint(list, UIRect.FromCenter(Vector2.Zero, new Vector2(260, 120)));

        UIRect track = list.ScrollBarTrack;
        Assert.False(track.IsEmpty);
        Assert.True(list.ScrollBarThumb.Height >= UIScrollBar.MIN_THUMB);
        Vector2 click = new(track.Center.X, track.Min.Y + 3.0f);
        Assert.Same(list, list.HitTest(click));
        list.OnPointerDown(click);
        list.OnPointerUp(click);
        Assert.True(list.Top > 0);

        Paint(list, UIRect.FromCenter(Vector2.Zero, new Vector2(260, 120)));
        UIRect thumb = list.ScrollBarThumb;
        Vector2 grab = thumb.Center;
        list.OnPointerDown(grab);
        list.OnPointerDrag(new Vector2(grab.X, list.ScrollBarTrack.Max.Y - thumb.Height * 0.5f));
        list.OnPointerUp(grab);

        Assert.Equal(0, list.Top);
    }

    [Fact]
    public void A_tree_scrollbar_can_be_clicked_and_dragged()
    {
        var tree = new TreeView
        {
            RowHeight = 20.0f,
            Items = [.. Enumerable.Range(0, 40).Select(i => new UITreeItem($"item {i}"))]
        };
        Paint(tree, UIRect.FromCenter(Vector2.Zero, new Vector2(300, 120)));

        UIRect track = tree.ScrollBarTrack;
        Assert.False(track.IsEmpty);
        Assert.True(tree.ScrollBarThumb.Height >= UIScrollBar.MIN_THUMB);
        Vector2 click = new(track.Center.X, track.Min.Y + 3.0f);
        Assert.Same(tree, tree.HitTest(click));
        tree.OnPointerDown(click);
        tree.OnPointerUp(click);
        Assert.True(tree.ScrollOffset > 0.0f);

        Paint(tree, UIRect.FromCenter(Vector2.Zero, new Vector2(300, 120)));
        UIRect thumb = tree.ScrollBarThumb;
        Vector2 grab = thumb.Center;
        tree.OnPointerDown(grab);
        tree.OnPointerDrag(new Vector2(grab.X, tree.ScrollBarTrack.Max.Y - thumb.Height * 0.5f));
        tree.OnPointerUp(grab);

        Assert.Equal(0.0f, tree.ScrollOffset, 0.01f);
    }

    [Fact]
    public void Overlay_scrollbar_reserves_no_layout_width_and_keeps_centered_children_centered()
    {
        var scroll = new ScrollPanel { Padding = default };
        var content = scroll.Add(new StackPanel { Spacing = 0.0f });
        var centered = content.Add(new Panel { Size = new Vector2(100.0f, 40.0f), Anchor = Origin.Center });
        content.Add(new Panel { Size = new Vector2(200.0f, 600.0f), Anchor = Origin.Center });

        scroll.MeasureTree(Skin);
        Assert.Equal(200.0f, scroll.DesiredSize.X, 0.01f);

        UIRect bounds = UIRect.FromCenter(Vector2.Zero, new Vector2(300.0f, 120.0f));
        Paint(scroll, bounds);

        Assert.True(scroll.MaxOffset > 0.0f);
        Assert.False(scroll.TrackBounds.IsEmpty);
        Assert.Equal(bounds.Width, content.Bounds.Width, 0.01f);
        Assert.Equal(scroll.Bounds.Center.X, content.Bounds.Center.X, 0.01f);
        Assert.Equal(scroll.Bounds.Center.X, centered.Bounds.Center.X, 0.01f);
    }

    [Fact]
    public void Scrollbar_state_is_hidden_at_rest_reveals_on_hover_or_scroll_holds_and_fades_smoothly()
    {
        Assert.Equal(0.85f, UIScrollBarState.HOLD_SECONDS, 0.001f);
        Assert.Equal(0.20f, UIScrollBarState.FADE_SECONDS, 0.001f);

        var state = new UIScrollBarState();
        state.SyncOffset(0.0f, motionAllowed: true);
        Assert.Equal(0.0f, state.Visibility, 0.001f);
        Assert.Equal(0.0f, state.Shown(keepLit: false), 0.001f);
        Assert.False(state.IsFading);
        Assert.False(state.Step(0.016f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(0.0f, state.Visibility, 0.001f);

        // Hover reveals immediately to 1.0 and fades back over FADE_SECONDS once the pointer leaves
        Assert.Equal(1.0f, state.Shown(keepLit: true), 0.001f);
        Assert.False(state.Step(0.016f, keepLit: true, activeScroll: false, motionAllowed: true));
        Assert.Equal(1.0f, state.Visibility, 0.001f);
        Assert.True(state.Step(UIScrollBarState.FADE_SECONDS * 0.5f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(0.5f, state.Visibility, 0.01f);
        Assert.True(state.IsFading);
        Assert.False(state.Step(UIScrollBarState.FADE_SECONDS * 0.5f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(0.0f, state.Visibility, 0.001f);
        Assert.False(state.IsFading);

        // Scroll offset change jumps to 1.0, holds for HOLD_SECONDS (0.85s), then fades over FADE_SECONDS (0.20s)
        state.SyncOffset(48.0f, motionAllowed: true);
        Assert.Equal(1.0f, state.Visibility, 0.001f);
        Assert.True(state.Step(0.50f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(1.0f, state.Visibility, 0.001f);
        Assert.True(state.Step(0.35f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(1.0f, state.Visibility, 0.001f);

        Assert.True(state.Step(0.10f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(0.5f, state.Visibility, 0.01f);
        Assert.True(state.IsFading);
        Assert.False(state.Step(0.10f, keepLit: false, activeScroll: false, motionAllowed: true));
        Assert.Equal(0.0f, state.Visibility, 0.001f);
        Assert.False(state.IsFading);

        // Reduced motion keeps scrollbars hidden when not hovered or dragged
        state.SyncOffset(96.0f, motionAllowed: false);
        Assert.Equal(0.0f, state.Visibility, 0.001f);
    }

    [Fact]
    public void HitTest_claims_overlay_grab_zone_before_overlapping_full_width_children_and_allows_drag()
    {
        var scroll = new ScrollPanel();
        var content = scroll.Add(new StackPanel { Stretch = true, Spacing = 0.0f });
        var topRow = content.Add(new Slider { Size = new Vector2(260.0f, 120.0f), Value = 0.5f });
        content.Add(new Panel { Size = new Vector2(260.0f, 480.0f) });
        Paint(scroll, UIRect.FromCenter(Vector2.Zero, new Vector2(260.0f, 120.0f)));

        UIRect track = scroll.TrackBounds;
        UIRect thumb = scroll.ThumbBounds;
        Assert.False(track.IsEmpty);
        Assert.Equal(scroll.Bounds.Width, topRow.Bounds.Width, 0.01f);

        // GrabZone extends left of TrackBounds by at least BarGap * 0.5f and intercepts before full-width children
        Vector2 grabPoint = new(track.Min.X - scroll.BarGap * 0.5f, thumb.Center.Y);
        Assert.True(topRow.Bounds.Contains(grabPoint));
        Assert.Same(scroll, scroll.HitTest(grabPoint));
        Assert.Same(topRow, scroll.HitTest(new Vector2(scroll.Bounds.Center.X, thumb.Center.Y)));

        scroll.OnPointerDown(grabPoint);
        Assert.True(scroll.IsDraggingBar);
        scroll.OnPointerDrag(new Vector2(grabPoint.X, track.Min.Y));
        scroll.OnPointerUp(new Vector2(grabPoint.X, track.Min.Y));

        Assert.False(scroll.IsDraggingBar);
        Assert.True(scroll.Offset > 0.0f);
        Assert.Equal(0.5f, topRow.Value);
    }
}
