using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

public partial class DockWorkspace
{
    private const int DOCKED_CHROME_PART = 0, FLOATING_CHROME_PART_BASE = 100, DRAG_OVERLAY_PART = 900;

    protected override void Update(float dt)
    {
        if (!IsHovered || Module is null)
        {
            Tooltip = string.Empty;
            return;
        }

        Vector2 pointer = PointerInLocal();
        string tip = string.Empty;

        for (int i = arrangedFloating.Count - 1; i >= 0; i--)
        {
            if (arrangedFloating[i].TitleRect.Contains(pointer))
            {
                tip = DockPaneHost.ResolveButtonTooltip(arrangedFloating[i].TitleButtons, pointer);
                break;
            }
            if (arrangedFloating[i].WindowRect.Contains(pointer))
                break;
        }

        if (tip.Length == 0)
        {
            for (int i = 0; i < arrangedDocked.Count; i++)
            {
                if (arrangedDocked[i].HeaderRect.Contains(pointer))
                {
                    tip = DockPaneHost.ResolveButtonTooltip(arrangedDocked[i].HeaderButtons, pointer);
                    break;
                }
            }
        }

        Tooltip = tip;
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        Vector2 pointer = PointerInLocal();
        UISurfaceContext hostCtx = ResolveSurfaceContext(skin);
        DockChromeStyle style = DockPaneHost.ResolveChromeStyle(Chrome, skin, in hostCtx);

        list.BeginPart(DOCKED_CHROME_PART);

        if (arrangedDocked.Count == 0 && centerContent is null && Bounds.Width > 0.0f && Bounds.Height > 0.0f && !hostCtx.Translucent && !hostCtx.IsValid)
            list.Surface(Bounds, UISurfaceRole.Panel, in hostCtx);

        for (int i = 0; i < arrangedDocked.Count; i++)
            PaintDockedGroupChrome(list, skin, style, in hostCtx, arrangedDocked[i], pointer);

        for (int i = 0; i < arrangedSplitters.Count; i++)
            PaintSplitter(list, style, arrangedSplitters[i], pointer);

        list.EndParts();
    }

    protected override void PaintChildren(UIDrawList list)
    {
        UISkin skin = list.Skin;
        Vector2 pointer = PointerInLocal();

        // 1. Center slot content.
        if (centerContent is not null && arrangedCenterRect is { Width: > 0.0f, Height: > 0.0f } centerRect)
        {
            list.PushClip(centerRect);
            centerContent.PaintTree(list);
            list.PopClip();
        }

        // 2. Visible active docked pane contents.
        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            ArrangedGroup group = arrangedDocked[i];
            if (group.ActivePane is not { } active || group.BodyRect.Width <= 0.0f || group.BodyRect.Height <= 0.0f)
                continue;

            list.PushClip(group.BodyRect);
            active.Content.PaintTree(list);
            list.PopClip();
        }

        // 3. Floating windows in back-to-front order (chrome + body + resize grip).
        for (int i = 0; i < arrangedFloating.Count; i++)
            PaintFloatingPane(list, skin, arrangedFloating[i], i, pointer);

        // 4. Live drag-to-dock preview & ghost pill above everything else (deferred if an unclipped external overlay host paints it).
        if (!HasActiveExternalDragOverlay())
            PaintDragOverlay(list);
    }

    /// <summary>Paints the active drag-to-dock preview and floating ghost pill onto <paramref name="list"/>.</summary>
    public void PaintDragOverlay(UIDrawList list)
    {
        if (dragMode is not (DragMode.DragPane or DragMode.FloatingMove))
            return;
        if (activeDropTarget is not { } drop)
            return;

        UISkin skin = list.Skin;
        list.BeginPart(DRAG_OVERLAY_PART);
        PaintDropTargetOverlay(list, skin, drop);
        if (dragMode == DragMode.DragPane && dragPaneId is not null && paneMap.TryGetValue(dragPaneId, out DockPane? dragged))
            PaintDragGhostPill(list, skin, dragged, dragPointer);
        list.EndParts();
    }

    private void SyncDragOverlayVisibility()
    {
        bool show = dragMode is DragMode.DragPane or DragMode.FloatingMove;
        for (int i = 0; i < createdOverlays.Count; i++)
            createdOverlays[i].Visible = show;
    }

    private DockDragOverlay CreateDragOverlayInternal()
    {
        var overlay = new DockDragOverlay(this)
        {
            Visible = dragMode is DragMode.DragPane or DragMode.FloatingMove
        };
        createdOverlays.Add(overlay);
        return overlay;
    }

    private bool HasActiveExternalDragOverlay()
    {
        for (int i = 0; i < createdOverlays.Count; i++)
        {
            DockDragOverlay overlay = createdOverlays[i];
            if (overlay.Parent is not null && overlay.VisibleInHierarchy && ReferenceEquals(overlay.Module, Module))
                return true;
        }
        return false;
    }

    private sealed class DockDragOverlay : UIComponent
    {
        private readonly DockWorkspace owner;

        public DockDragOverlay(DockWorkspace owner)
        {
            this.owner = owner;
            Fill = UIFill.Both;
            ZOffset = 1000;
            Visible = false;
        }

        protected override bool HitTestVisible => false;

        protected override void Paint(UIDrawList list) => owner.PaintDragOverlay(list);
    }

    private void PaintDockedGroupChrome(UIDrawList list, UISkin skin, DockChromeStyle style, in UISurfaceContext hostCtx, ArrangedGroup group, Vector2 pointer)
    {
        bool isActiveGroup = group.ActivePane?.Id == ActivePaneId;
        DockPaneHost.PaintGroupChrome(
            list,
            skin,
            style,
            in hostCtx,
            group.Rect,
            group.HeaderRect,
            group.SubtitleRect,
            group.ActivePane,
            group.Node.ActivePaneId,
            id => paneMap.TryGetValue(id, out DockPane? p) ? p : null,
            Resolve,
            group.Tabs,
            group.HeaderButtons,
            group.TitleMinX,
            group.TitleMaxX,
            isActiveGroup,
            IsHovered,
            IsPressed,
            pointer);
    }

    private void PaintSplitter(UIDrawList list, DockChromeStyle style, ArrangedSplitter splitter, Vector2 pointer)
    {
        bool dragging = dragMode == DragMode.Splitter && ReferenceEquals(activeSplitter, splitter);
        bool hovered = dragging || (IsHovered && splitter.HitRect.Contains(pointer));
        bool verticalLine = splitter.Node.Orientation == DockSplitOrientation.Horizontal;
        UISplitterChrome.Paint(
            list,
            splitter.VisualRect,
            verticalLine,
            hovered,
            dragging,
            drawIdleHairline: style != DockChromeStyle.Carded);
    }

    private void PaintFloatingPane(UIDrawList list, UISkin skin, ArrangedFloating floating, int zOrder, Vector2 pointer)
    {
        list.BeginPart(FLOATING_CHROME_PART_BASE + zOrder);

        UISkinTokens tokens = skin.Tokens;
        UISurfaceRecipe overlay = tokens.ResolveSurface(UISurfaceRole.Overlay);
        UIElevationRecipe shadow = tokens.ResolveElevation(UIElevation.Popup);
        float corner = overlay.Radius;
        UIRect win = floating.WindowRect;

        if (shadow.Blur > 0.0f && shadow.Alpha > 0.0f)
            list.Shadow(win, corner, shadow.Blur, new Vector4(0.0f, 0.0f, 0.0f, shadow.Alpha), shadow.Offset);

        UIGlass? popupGlass = Module?.Compositor.PopupGlass;
        if (popupGlass is { } frosted)
            list.Glass(win, corner, frosted, overlay.Fill);
        // Keep floating panes strongly backed so content stays crisp even over live GPU viewports that glass cannot blur.
        Vector4 fill = overlay.Fill with { W = MathF.Max(overlay.Fill.W, 0.96f) };
        list.RoundRect(win, corner, fill);

        // Single hairline under title/subtitle.
        UIRect bottomEdge = floating.SubtitleRect.Height > 0.0f ? floating.SubtitleRect : floating.TitleRect;
        list.Rect(
            new UIRect(bottomEdge.Min, new Vector2(bottomEdge.Max.X, bottomEdge.Min.Y + MathF.Max(1.0f, tokens.Metrics.BorderWidth))),
            tokens.ResolveSeparator());

        var titleTextRect = new UIRect(new Vector2(floating.TitleMinX, floating.TitleRect.Min.Y), new Vector2(floating.TitleMaxX, floating.TitleRect.Max.Y));
        bool isActive = floating.Pane.Id == ActivePaneId;
        list.PushClip(titleTextRect);
        UITabChrome.PaintTitle(
            list,
            titleTextRect,
            floating.Pane.Icon,
            Resolve(floating.Pane.Title),
            string.IsNullOrWhiteSpace(floating.Pane.Context) ? null : Resolve(floating.Pane.Context),
            isActive ? tokens.ResolveInk(UIInkRole.Primary) : tokens.ResolveInk(UIInkRole.Secondary),
            bold: isActive,
            horizontalPad: 6.0f);
        list.PopClip();

        if (floating.Pane.Subtitle.Length > 0 && floating.SubtitleRect.Width > 12.0f && floating.SubtitleRect.Height > 0.0f)
        {
            string sub = Resolve(floating.Pane.Subtitle);
            float subScale = skin.TextScale * 0.84f;
            string fitted = UITextTrim.Fit(list.Font, sub, subScale, floating.SubtitleRect.Width - 16.0f, UITextTrimming.End, bold: false, markup: false);
            float tall = list.Font.Measure(fitted, subScale, false).Y;
            list.PushClip(floating.SubtitleRect);
            list.Text(fitted, new Vector2(floating.SubtitleRect.Min.X + 8.0f, floating.SubtitleRect.Center.Y + tall * 0.5f), subScale, tokens.ResolveInk(UIInkRole.Muted), false, UITextStyle.None, default);
            list.PopClip();
        }

        DockPaneHost.PaintChromeButtons(list, floating.TitleButtons, IsHovered, IsPressed, pointer);

        Vector4 rim = popupGlass is not null && !tokens.IsSquare
            ? tokens.PopupGlassEdge
            : (isActive ? skin.AccentColor with { W = 0.55f } : overlay.Border);
        list.RoundOutline(win, corner, MathF.Max(1.0f, tokens.Metrics.BorderWidth), rim);

        // Floating pane content clipped inside its body.
        if (floating.BodyRect.Width > 0.0f && floating.BodyRect.Height > 0.0f)
        {
            list.PushClip(floating.BodyRect);
            floating.Pane.Content.PaintTree(list);
            list.PopClip();
        }

        // Subtle bottom-right resize indicator visible on hover/drag.
        bool gripActive = (IsHovered && floating.GripRect.Contains(pointer)) || (dragMode == DragMode.FloatingResize && ReferenceEquals(activeFloating, floating));
        if (gripActive)
        {
            Vector4 gripColor = tokens.ResolveInk(UIInkRole.Primary) with { W = 0.65f };
            float bend = MathF.Max(corner, 8.0f);
            Vector2 middle = new(win.Max.X - bend, win.Min.Y + bend);
            float reach = bend - 4.0f;
            for (int i = 0; i < 3; i++)
            {
                float angle = MathF.PI * (-0.4f + 0.15f * i);
                Vector2 dot = middle + new Vector2(MathF.Cos(angle), MathF.Sin(angle)) * reach;
                list.RoundRect(new UIRect(dot - new Vector2(1.25f), dot + new Vector2(1.25f)), 1.25f, gripColor);
            }
        }

        list.EndParts();
    }

    private void PaintDropTargetOverlay(UIDrawList list, UISkin skin, DockDropTarget target)
    {
        UIRect preview = target.PreviewRect;
        if (preview.Width <= 0.0f || preview.Height <= 0.0f)
            return;

        UISkinTokens tokens = skin.Tokens;
        UISurfaceRecipe overlay = tokens.ResolveSurface(UISurfaceRole.Overlay);
        float radius = tokens.Metrics.RadiusMd;
        Vector4 fill = skin.AccentColor with { W = target.Zone == DockDropZone.Float ? 0.10f : 0.18f };
        Vector4 rim = skin.AccentColor with { W = 0.85f };

        list.RoundRect(preview, radius, fill);
        list.RoundOutline(preview, radius, 1.5f, rim);

        Vector2 c = preview.Center;
        if (target.Zone == DockDropZone.ExternalZone && !string.IsNullOrWhiteSpace(target.ExternalLabel))
        {
            string label = Resolve(target.ExternalLabel);
            float scale = skin.TextScale * 0.92f;
            Vector2 textSize = list.Font.Measure(label, scale, markup: false);
            float pillW = Math.Clamp(textSize.X + 22.0f, 64.0f, MathF.Max(64.0f, preview.Width - 12.0f));
            UIRect pill = UIRect.FromCenter(c, new Vector2(pillW, 24.0f));
            list.RoundRect(pill, tokens.Metrics.RadiusMd, overlay.Fill);
            list.RoundOutline(pill, tokens.Metrics.RadiusMd, 1.0f, rim);
            list.PushClip(pill);
            list.Text(label, new Vector2(c.X - MathF.Min(textSize.X, pillW - 12.0f) * 0.5f, c.Y + textSize.Y * 0.5f), scale, tokens.ResolveInk(UIInkRole.Primary), false, UITextStyle.Bold, default);
            list.PopClip();
            return;
        }

        // Minimal centered geometric drop badge indicating zone direction or tab group.
        UIRect glyphBox = UIRect.FromCenter(c, new Vector2(28.0f, 22.0f));
        list.RoundRect(glyphBox, tokens.Metrics.RadiusSm, overlay.Fill);
        list.RoundOutline(glyphBox, tokens.Metrics.RadiusSm, 1.0f, rim);

        UIRect inner = glyphBox.Shrink(new UIEdges(4.0f));
        UIRect indicator = target.Zone switch
        {
            DockDropZone.Left or DockDropZone.WorkspaceLeft => new UIRect(inner.Min, new Vector2(inner.Min.X + inner.Width * 0.42f, inner.Max.Y)),
            DockDropZone.Right or DockDropZone.WorkspaceRight => new UIRect(new Vector2(inner.Max.X - inner.Width * 0.42f, inner.Min.Y), inner.Max),
            DockDropZone.Top or DockDropZone.WorkspaceTop => new UIRect(new Vector2(inner.Min.X, inner.Max.Y - inner.Height * 0.45f), inner.Max),
            DockDropZone.Bottom or DockDropZone.WorkspaceBottom => new UIRect(inner.Min, new Vector2(inner.Max.X, inner.Min.Y + inner.Height * 0.45f)),
            _ => inner
        };
        list.RoundRect(indicator, MathF.Min(2.0f, tokens.Metrics.RadiusSm), rim);
    }

    private void PaintDragGhostPill(UIDrawList list, UISkin skin, DockPane pane, Vector2 cursor)
    {
        UISkinTokens tokens = skin.Tokens;
        UISurfaceRecipe overlay = tokens.ResolveSurface(UISurfaceRole.Overlay);
        UIElevationRecipe shadow = tokens.ResolveElevation(UIElevation.Drag);

        string title = Resolve(pane.Title);
        float scale = skin.TextScale * 0.92f;
        float textW = skin.Font.Measure(title, scale, markup: false).X;
        float pillW = Math.Clamp(textW + 34.0f, 110.0f, 220.0f);
        float pillH = EffectiveHeaderHeight;

        var pill = new UIRect(
            new Vector2(cursor.X + 12.0f, cursor.Y - pillH - 8.0f),
            new Vector2(cursor.X + 12.0f + pillW, cursor.Y - 8.0f));

        float corner = tokens.Metrics.RadiusMd;
        if (shadow.Blur > 0.0f && shadow.Alpha > 0.0f)
            list.Shadow(pill, corner, shadow.Blur, new Vector4(0.0f, 0.0f, 0.0f, shadow.Alpha), shadow.Offset);
        list.RoundRect(pill, corner, overlay.Fill);
        list.RoundOutline(pill, corner, 1.0f, skin.AccentColor with { W = 0.75f });
        list.PushClip(pill);
        UITabChrome.PaintTitle(list, pill, pane.Icon, title, context: null, tokens.ResolveInk(UIInkRole.Primary), bold: true, horizontalPad: 8.0f);
        list.PopClip();
    }

    private Vector2 PointerInLocal() => Module is { } mod ? mod.ToLocal(mod.Compositor.Pointer.Position) : default;
}
