using System.Numerics;

using Horizon.UI.Drawing;

namespace Horizon.UI.Components;

public partial class DockWorkspace
{
    private enum DragMode
    {
        None,
        Splitter,
        ButtonPress,
        HeaderArmed,
        DragPane,
        FloatingMove,
        FloatingResize
    }

    private DragMode dragMode;
    private Vector2 pressPoint;
    private Vector2 dragPointer;
    private bool layoutDirtyDuringDrag;

    // Splitter drag state
    private ArrangedSplitter? activeSplitter;
    private float splitterStartRatio;

    // Button click state
    private DockPaneHost.ButtonSlot pressedButton;
    private string? pressedButtonPaneId;
    private bool pressedButtonFloating;

    // Pane / tab drag state
    private string? dragPaneId;
    private DockDropTarget? activeDropTarget;
    private bool activeDropTargetsCenterEdge;

    // Floating move / resize state
    private ArrangedFloating? activeFloating;
    private float floatStartX, floatStartY, floatStartW, floatStartH;

    internal override UIComponent? HitTest(Vector2 point, Vector2 moved = default)
    {
        if (!Visible || IsOnHiddenLayer)
            return null;

        Vector2 drawn = Module?.Compositor.DrawnMove(this) ?? Vector2.Zero;
        point -= drawn - moved;

        if (VisualOffset != Vector2.Zero || VisualScale != Vector2.One)
        {
            if (VisualScale.X == 0.0f || VisualScale.Y == 0.0f)
                return null;

            point = Bounds.Center + (point - VisualOffset - Bounds.Center) / VisualScale;
        }

        if (ClipsChildren && !Bounds.Contains(point))
            return null;

        // 1. Floating windows front-to-back block everything behind them.
        for (int i = arrangedFloating.Count - 1; i >= 0; i--)
        {
            ArrangedFloating floating = arrangedFloating[i];
            if (!floating.WindowRect.Contains(point))
                continue;

            if (floating.GripRect.Contains(point) || floating.TitleRect.Contains(point))
                return this;

            if (floating.BodyRect.Contains(point) && floating.Pane.Content.HitTest(point, drawn) is { } childHit)
                return childHit;

            return this;
        }

        // 2. Interactive splitter bars.
        for (int i = 0; i < arrangedSplitters.Count; i++)
        {
            if (arrangedSplitters[i].HitRect.Contains(point))
                return this;
        }

        // 3. Docked header / tab chrome.
        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            if (arrangedDocked[i].HeaderRect.Contains(point))
                return this;
        }

        // 4. Active visible docked content and center content.
        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            ArrangedGroup group = arrangedDocked[i];
            if (group.ActivePane is { } active && group.BodyRect.Contains(point) && active.Content.HitTest(point, drawn) is { } childHit)
                return childHit;
        }

        if (centerContent is not null && arrangedCenterRect is { } centerRect && centerRect.Contains(point))
        {
            if (centerContent.HitTest(point, drawn) is { } centerHit)
                return centerHit;
        }

        return HitTestVisible && Bounds.Contains(point) ? this : null;
    }

    protected internal override bool KeepsTouchDrag(Vector2 point)
    {
        for (int i = arrangedFloating.Count - 1; i >= 0; i--)
        {
            if (arrangedFloating[i].TitleRect.Contains(point) || arrangedFloating[i].GripRect.Contains(point))
                return true;
        }

        for (int i = 0; i < arrangedSplitters.Count; i++)
        {
            if (arrangedSplitters[i].HitRect.Contains(point))
                return true;
        }

        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            if (arrangedDocked[i].HeaderRect.Contains(point))
                return true;
        }

        return base.KeepsTouchDrag(point);
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        ResetDragState();
        pressPoint = point;
        dragPointer = point;

        // 1. Floating windows front-to-back.
        for (int i = arrangedFloating.Count - 1; i >= 0; i--)
        {
            ArrangedFloating floating = arrangedFloating[i];
            if (!floating.WindowRect.Contains(point))
                continue;

            string paneId = floating.Pane.Id;
            BringFloatingToFront(paneId);
            SetActivePane(paneId);

            if (DockPaneHost.TryFindButton(floating.TitleButtons, point, out DockPaneHost.ButtonSlot btn))
            {
                dragMode = DragMode.ButtonPress;
                pressedButton = btn;
                pressedButtonPaneId = paneId;
                pressedButtonFloating = true;
                ArrangeCurrentBounds();
                return;
            }

            if (floating.GripRect.Contains(point))
            {
                dragMode = DragMode.FloatingResize;
                activeFloating = floating;
                dragPaneId = paneId;
                floatStartW = floating.State.Width;
                floatStartH = floating.State.Height;
                floatStartX = floating.State.X;
                floatStartY = floating.State.Y;
                ArrangeCurrentBounds();
                return;
            }

            if (floating.TitleRect.Contains(point))
            {
                dragMode = DragMode.FloatingMove;
                SyncDragOverlayVisibility();
                activeFloating = floating;
                dragPaneId = paneId;
                floatStartX = floating.State.X;
                floatStartY = floating.State.Y;
                ArrangeCurrentBounds();
                return;
            }

            ArrangeCurrentBounds();
            return;
        }

        // 2. Splitter bars.
        for (int i = 0; i < arrangedSplitters.Count; i++)
        {
            ArrangedSplitter splitter = arrangedSplitters[i];
            if (!splitter.HitRect.Contains(point))
                continue;

            dragMode = DragMode.Splitter;
            activeSplitter = splitter;
            splitterStartRatio = splitter.Node.Ratio;
            return;
        }

        // 3. Docked header / tabs.
        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            ArrangedGroup group = arrangedDocked[i];
            if (!group.HeaderRect.Contains(point))
                continue;

            string? headerPaneId = group.ActivePane?.Id;
            if (headerPaneId is not null && DockPaneHost.TryFindButton(group.HeaderButtons, point, out DockPaneHost.ButtonSlot btn))
            {
                dragMode = DragMode.ButtonPress;
                pressedButton = btn;
                pressedButtonPaneId = headerPaneId;
                pressedButtonFloating = false;
                return;
            }

            string? hitPaneId = headerPaneId;
            for (int t = 0; t < group.Tabs.Count; t++)
            {
                if (group.Tabs[t].Rect.Contains(point))
                {
                    hitPaneId = group.Tabs[t].PaneId;
                    break;
                }
            }

            if (hitPaneId is not null)
            {
                if (group.Node.ActivePaneId != hitPaneId)
                {
                    group.Node.ActivePaneId = hitPaneId;
                    SetActivePane(hitPaneId);
                    ArrangeCurrentBounds();
                    NotifyLayoutChanged();
                }
                else
                {
                    SetActivePane(hitPaneId);
                }

                if (paneMap.TryGetValue(hitPaneId, out DockPane? hitPane) && (hitPane.CanDock || hitPane.CanFloat))
                {
                    dragMode = DragMode.HeaderArmed;
                    dragPaneId = hitPaneId;
                }
            }

            return;
        }
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        dragPointer = point;

        switch (dragMode)
        {
            case DragMode.Splitter when activeSplitter is { } splitter:
            {
                float delta = splitter.Node.Orientation == DockSplitOrientation.Horizontal
                    ? point.X - pressPoint.X
                    : pressPoint.Y - point.Y;

                float newRatio = ComputeAdjustedRatio(splitter, splitterStartRatio, delta);
                if (MathF.Abs(newRatio - splitter.Node.Ratio) > 0.0001f)
                {
                    splitter.Node.Ratio = newRatio;
                    layoutDirtyDuringDrag = true;
                    ArrangeCurrentBounds();
                }
                break;
            }

            case DragMode.HeaderArmed when dragPaneId is not null:
                if (Vector2.Distance(point, pressPoint) >= DRAG_THRESHOLD)
                {
                    dragMode = DragMode.DragPane;
                    SyncDragOverlayVisibility();
                    UpdateActiveDropTarget(point, allowFloatFallback: true);
                }
                break;

            case DragMode.DragPane when dragPaneId is not null:
                UpdateActiveDropTarget(point, allowFloatFallback: true);
                break;

            case DragMode.FloatingMove when activeFloating is { } moving && dragPaneId is not null:
            {
                Vector2 delta = point - pressPoint;
                moving.State.X = floatStartX + delta.X;
                moving.State.Y = floatStartY + delta.Y;
                ClampFloatingState(moving.State, moving.Pane);
                layoutDirtyDuringDrag = true;
                ArrangeCurrentBounds();

                if (moving.Pane.CanDock && Vector2.Distance(point, pressPoint) >= DRAG_THRESHOLD)
                    UpdateActiveDropTarget(point, allowFloatFallback: false);
                else
                {
                    activeDropTarget = null;
                    activeDropTargetsCenterEdge = false;
                }
                break;
            }

            case DragMode.FloatingResize when activeFloating is { } resizing:
            {
                Vector2 delta = point - pressPoint;
                float minW = resizing.Pane.MinSize.X;
                float minH = resizing.Pane.MinSize.Y + EffectiveHeaderHeight;
                float newW = MathF.Max(minW, floatStartW + delta.X);
                float newH = MathF.Max(minH, floatStartH - delta.Y);
                float topY = floatStartY + floatStartH;

                if (arrangedContentRect.Height > 0.0f)
                {
                    newH = MathF.Min(newH, topY);
                    newW = MathF.Min(newW, MathF.Max(minW, arrangedContentRect.Width - floatStartX));
                }

                resizing.State.Width = newW;
                resizing.State.Height = newH;
                resizing.State.Y = topY - newH;
                ClampFloatingState(resizing.State, resizing.Pane);
                layoutDirtyDuringDrag = true;
                ArrangeCurrentBounds();
                break;
            }
        }
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        dragPointer = point;

        switch (dragMode)
        {
            case DragMode.ButtonPress when pressedButtonPaneId is not null:
                ExecuteHeaderButtonIfInside(point, pressedButtonPaneId, pressedButton, pressedButtonFloating);
                break;

            case DragMode.Splitter when layoutDirtyDuringDrag:
                NotifyLayoutChanged();
                break;

            case DragMode.FloatingResize when layoutDirtyDuringDrag:
                if (activeFloating is { } resized)
                    CaptureRememberedPlacement(resized.Pane.Id);
                NotifyLayoutChanged();
                break;

            case DragMode.FloatingMove when activeFloating is { } moved:
                if (activeDropTarget is { Zone: not DockDropZone.Float } dropTarget && moved.Pane.CanDock)
                {
                    ApplyDropTarget(moved.Pane.Id, dropTarget, activeDropTargetsCenterEdge, point);
                }
                else if (layoutDirtyDuringDrag)
                {
                    CaptureRememberedPlacement(moved.Pane.Id);
                    NotifyLayoutChanged();
                }
                break;

            case DragMode.DragPane when dragPaneId is not null:
                if (activeDropTarget is { } target)
                    ApplyDropTarget(dragPaneId, target, activeDropTargetsCenterEdge, point);
                break;
        }

        ResetDragState();
    }

    internal DockDropTarget? ResolveDropTarget(Vector2 point, string? draggingPaneId = null) =>
        ResolveDropTargetCore(point, draggingPaneId ?? dragPaneId, allowFloatFallback: true, out _);

    /// <summary>Begins dragging <paramref name="paneId"/> from an external host region into this workspace or another external zone.</summary>
    public bool BeginExternalPaneDrag(string paneId, Vector2 modulePointer)
    {
        if (string.IsNullOrWhiteSpace(paneId) || !paneMap.ContainsKey(paneId))
            return false;

        ResetDragState();
        dragMode = DragMode.DragPane;
        SyncDragOverlayVisibility();
        dragPaneId = paneId;
        pressPoint = modulePointer;
        dragPointer = modulePointer;
        UpdateActiveDropTarget(modulePointer, allowFloatFallback: true);
        return true;
    }

    /// <summary>Updates the live drop preview target while dragging an externally hosted pane.</summary>
    public void UpdateExternalPaneDrag(Vector2 modulePointer)
    {
        if (dragMode != DragMode.DragPane || dragPaneId is null)
            return;

        dragPointer = modulePointer;
        UpdateActiveDropTarget(modulePointer, allowFloatFallback: true);
    }

    /// <summary>Completes an external pane drag at <paramref name="modulePointer"/> and returns true if the pane was moved or floated.</summary>
    public bool EndExternalPaneDrag(Vector2 modulePointer)
    {
        if (dragMode != DragMode.DragPane || dragPaneId is null)
        {
            ResetDragState();
            return false;
        }

        dragPointer = modulePointer;
        UpdateActiveDropTarget(modulePointer, allowFloatFallback: true);

        string paneId = dragPaneId;
        DockDropTarget? target = activeDropTarget;
        bool targetsCenterEdge = activeDropTargetsCenterEdge;
        ResetDragState();

        if (target is not { } resolved)
            return false;

        if (resolved.Zone == DockDropZone.ExternalZone &&
            resolved.ExternalZoneId is { Length: > 0 } targetZoneId &&
            layout.ExternalZones.TryGetValue(paneId, out string? currentZoneId) &&
            string.Equals(currentZoneId, targetZoneId, StringComparison.Ordinal))
        {
            return false;
        }

        return ApplyDropTarget(paneId, resolved, targetsCenterEdge, modulePointer);
    }

    /// <summary>Cancels an active external pane drag without modifying layout.</summary>
    public void CancelExternalPaneDrag() => ResetDragState();

    private void UpdateActiveDropTarget(Vector2 point, bool allowFloatFallback)
    {
        activeDropTarget = ResolveDropTargetCore(point, dragPaneId, allowFloatFallback, out bool targetsCenterEdge);
        activeDropTargetsCenterEdge = targetsCenterEdge;
    }

    private DockDropTarget? ResolveDropTargetCore(
        Vector2 point,
        string? paneId,
        bool allowFloatFallback,
        out bool targetsCenterEdge)
    {
        targetsCenterEdge = false;
        DockPane? pane = paneId is not null && paneMap.TryGetValue(paneId, out DockPane? found) ? found : null;
        bool canDock = pane?.CanDock ?? true;
        bool canFloat = pane?.CanFloat ?? true;

        if (!canDock)
            return canFloat && allowFloatFallback ? CreateFloatDropTarget(pane, point) : null;

        // 1. Workspace outer edge docking strips.
        if (arrangedContentRect.Width > WORKSPACE_EDGE_MARGIN * 2.0f &&
            arrangedContentRect.Height > WORKSPACE_EDGE_MARGIN * 2.0f &&
            arrangedContentRect.Contains(point))
        {
            float dLeft = point.X - arrangedContentRect.Min.X;
            float dRight = arrangedContentRect.Max.X - point.X;
            float dBottom = point.Y - arrangedContentRect.Min.Y;
            float dTop = arrangedContentRect.Max.Y - point.Y;
            float best = MathF.Min(MathF.Min(dLeft, dRight), MathF.Min(dBottom, dTop));

            if (best <= WORKSPACE_EDGE_MARGIN)
            {
                if (best == dLeft)
                    return new DockDropTarget(null, DockDropZone.WorkspaceLeft, EdgePreview(arrangedContentRect, DockDropZone.WorkspaceLeft));
                if (best == dRight)
                    return new DockDropTarget(null, DockDropZone.WorkspaceRight, EdgePreview(arrangedContentRect, DockDropZone.WorkspaceRight));
                if (best == dTop)
                    return new DockDropTarget(null, DockDropZone.WorkspaceTop, EdgePreview(arrangedContentRect, DockDropZone.WorkspaceTop));
                return new DockDropTarget(null, DockDropZone.WorkspaceBottom, EdgePreview(arrangedContentRect, DockDropZone.WorkspaceBottom));
            }
        }

        // 2. Center slot: outer 25% edges allow Left/Right/Top/Bottom split around center; center checks external zones then Float if dragging.
        if (arrangedCenterRect is { } centerRect && centerRect.Contains(point))
        {
            if (TryResolveEdgeZone(centerRect, point, out DockDropZone centerEdge))
            {
                targetsCenterEdge = true;
                return new DockDropTarget(null, centerEdge, EdgePreview(centerRect, centerEdge));
            }

            if (TryResolveExternalZone(point, out DockDropTarget centerExternal))
                return centerExternal;

            return canFloat && allowFloatFallback ? CreateFloatDropTarget(pane, point) : null;
        }

        // 3. Docked pane groups: 25% outer edges split; header or center 50% tabs into group.
        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            ArrangedGroup group = arrangedDocked[i];
            if (!group.Rect.Contains(point))
                continue;

            bool isSoleSelf = paneId is not null && group.Node.PaneIds.Count == 1 && group.Node.PaneIds[0] == paneId;
            if (isSoleSelf)
            {
                // Avoid splitting/tabbing a sole-pane group onto itself; allow float only once moved cleanly out of header.
                return null;
            }

            string? targetId = group.ActivePane?.Id ?? (group.Node.PaneIds.Count > 0 ? group.Node.PaneIds[0] : null);
            if (targetId is null)
                continue;

            if (group.HeaderRect.Contains(point))
                return new DockDropTarget(targetId, DockDropZone.Tab, group.Rect);

            if (TryResolveEdgeZone(group.BodyRect, point, out DockDropZone paneEdge))
                return new DockDropTarget(targetId, paneEdge, EdgePreview(group.Rect, paneEdge));

            return new DockDropTarget(targetId, DockDropZone.Tab, group.Rect);
        }

        if (TryResolveExternalZone(point, out DockDropTarget externalTarget))
            return externalTarget;

        return canFloat && allowFloatFallback ? CreateFloatDropTarget(pane, point) : null;
    }

    private bool TryResolveExternalZone(Vector2 point, out DockDropTarget target)
    {
        for (int i = 0; i < attachedZones.Count; i++)
        {
            DockZoneHost zone = attachedZones[i];
            UIRect bounds = zone.ResolveDropBounds();
            if (bounds.IsEmpty || !bounds.Contains(point))
                continue;

            UIRect preview = PreviewForExternalZone(bounds, zone.PreviewSide);
            target = new DockDropTarget(null, DockDropZone.ExternalZone, preview, zone.ZoneId, zone.Label);
            return true;
        }

        target = default;
        return false;
    }

    private static UIRect PreviewForExternalZone(UIRect bounds, DockSide side) => side switch
    {
        DockSide.Left => new UIRect(bounds.Min, new Vector2(bounds.Min.X + bounds.Width * 0.5f, bounds.Max.Y)),
        DockSide.Right => new UIRect(new Vector2(bounds.Max.X - bounds.Width * 0.5f, bounds.Min.Y), bounds.Max),
        DockSide.Top => new UIRect(new Vector2(bounds.Min.X, bounds.Max.Y - bounds.Height * 0.5f), bounds.Max),
        DockSide.Bottom => new UIRect(bounds.Min, new Vector2(bounds.Max.X, bounds.Min.Y + bounds.Height * 0.5f)),
        _ => bounds
    };

    private DockDropTarget CreateFloatDropTarget(DockPane? pane, Vector2 point)
    {
        float headerH = EffectiveHeaderHeight;
        float w = pane is not null ? MathF.Max(pane.MinSize.X, pane.DefaultFloatSize.X) : 320.0f;
        float h = pane is not null ? MathF.Max(pane.MinSize.Y + headerH, pane.DefaultFloatSize.Y) : 240.0f;
        var rect = new UIRect(
            new Vector2(point.X - w * 0.5f, point.Y - h + headerH * 0.5f),
            new Vector2(point.X + w * 0.5f, point.Y + headerH * 0.5f));
        return new DockDropTarget(null, DockDropZone.Float, rect);
    }

    private static bool TryResolveEdgeZone(UIRect area, Vector2 point, out DockDropZone zone)
    {
        float dxLeft = (point.X - area.Min.X) / MathF.Max(1.0f, area.Width);
        float dxRight = (area.Max.X - point.X) / MathF.Max(1.0f, area.Width);
        float dyBottom = (point.Y - area.Min.Y) / MathF.Max(1.0f, area.Height);
        float dyTop = (area.Max.Y - point.Y) / MathF.Max(1.0f, area.Height);

        float minNorm = MathF.Min(MathF.Min(dxLeft, dxRight), MathF.Min(dyBottom, dyTop));
        if (minNorm > EDGE_FRACTION)
        {
            zone = DockDropZone.Tab;
            return false;
        }

        if (minNorm == dxLeft) zone = DockDropZone.Left;
        else if (minNorm == dxRight) zone = DockDropZone.Right;
        else if (minNorm == dyTop) zone = DockDropZone.Top;
        else zone = DockDropZone.Bottom;
        return true;
    }

    private static UIRect EdgePreview(UIRect area, DockDropZone zone) => zone switch
    {
        DockDropZone.Left => new UIRect(area.Min, new Vector2(area.Min.X + area.Width * 0.5f, area.Max.Y)),
        DockDropZone.Right => new UIRect(new Vector2(area.Min.X + area.Width * 0.5f, area.Min.Y), area.Max),
        DockDropZone.Top => new UIRect(new Vector2(area.Min.X, area.Min.Y + area.Height * 0.5f), area.Max),
        DockDropZone.Bottom => new UIRect(area.Min, new Vector2(area.Max.X, area.Min.Y + area.Height * 0.5f)),
        DockDropZone.WorkspaceLeft => new UIRect(area.Min, new Vector2(area.Min.X + area.Width * 0.25f, area.Max.Y)),
        DockDropZone.WorkspaceRight => new UIRect(new Vector2(area.Max.X - area.Width * 0.25f, area.Min.Y), area.Max),
        DockDropZone.WorkspaceTop => new UIRect(new Vector2(area.Min.X, area.Max.Y - area.Height * 0.25f), area.Max),
        DockDropZone.WorkspaceBottom => new UIRect(area.Min, new Vector2(area.Max.X, area.Min.Y + area.Height * 0.25f)),
        _ => area
    };

    private bool ApplyDropTarget(string paneId, DockDropTarget target, bool targetsCenterEdge, Vector2 pointerPoint)
    {
        if (!paneMap.TryGetValue(paneId, out DockPane? pane))
            return false;

        switch (target.Zone)
        {
            case DockDropZone.Float:
                if (!pane.CanFloat)
                    return false;

                UIRect floatRect = CreateFloatDropTarget(pane, pointerPoint).PreviewRect;
                FloatPane(paneId, floatRect);
                return true;

            case DockDropZone.Tab when target.TargetPaneId is not null:
                DockPaneTo(paneId, DockSide.Center, target.TargetPaneId);
                return true;

            case DockDropZone.Left:
            case DockDropZone.Right:
            case DockDropZone.Top:
            case DockDropZone.Bottom:
                DockSide edgeSide = target.Zone switch
                {
                    DockDropZone.Left => DockSide.Left,
                    DockDropZone.Right => DockSide.Right,
                    DockDropZone.Top => DockSide.Top,
                    _ => DockSide.Bottom
                };
                if (targetsCenterEdge && FindCenterSlot(layout.Root) is { } centerGroup)
                {
                    RemovePaneFromTreeAndFloating(paneId);
                    layout.Visibility[paneId] = true;
                    SplitGroupWithPane(centerGroup, paneId, edgeSide, ClampRatio(pane.DefaultRatio));
                    SetActivePane(paneId);
                    CaptureRememberedPlacement(paneId);
                    ArrangeCurrentBounds();
                    NotifyLayoutChanged();
                }
                else
                {
                    DockPaneTo(paneId, edgeSide, target.TargetPaneId, 0.5f);
                }
                return true;

            case DockDropZone.WorkspaceLeft:
                DockPaneTo(paneId, DockSide.Left, null, ClampRatio(pane.DefaultRatio));
                return true;

            case DockDropZone.WorkspaceRight:
                DockPaneTo(paneId, DockSide.Right, null, ClampRatio(pane.DefaultRatio));
                return true;

            case DockDropZone.WorkspaceTop:
                DockPaneTo(paneId, DockSide.Top, null, ClampRatio(pane.DefaultRatio));
                return true;

            case DockDropZone.WorkspaceBottom:
                DockPaneTo(paneId, DockSide.Bottom, null, ClampRatio(pane.DefaultRatio));
                return true;

            case DockDropZone.ExternalZone when target.ExternalZoneId is { Length: > 0 } extZoneId:
                return DockPaneToExternalZone(paneId, extZoneId);

            default:
                return false;
        }
    }

    private void ExecuteHeaderButtonIfInside(Vector2 point, string paneId, DockPaneHost.ButtonSlot button, bool fromFloating)
    {
        UIRect? liveRect = null;
        if (fromFloating)
        {
            for (int i = 0; i < arrangedFloating.Count; i++)
            {
                if (arrangedFloating[i].Pane.Id == paneId)
                {
                    foreach (DockPaneHost.ButtonSlot slot in arrangedFloating[i].TitleButtons)
                    {
                        if (slot.Kind == button.Kind && slot.ActionIndex == button.ActionIndex && slot.IsLeading == button.IsLeading)
                        {
                            liveRect = slot.Rect;
                            break;
                        }
                    }
                    break;
                }
            }
        }
        else
        {
            for (int i = 0; i < arrangedDocked.Count; i++)
            {
                if (arrangedDocked[i].ActivePane?.Id == paneId)
                {
                    foreach (DockPaneHost.ButtonSlot slot in arrangedDocked[i].HeaderButtons)
                    {
                        if (slot.Kind == button.Kind && slot.ActionIndex == button.ActionIndex && slot.IsLeading == button.IsLeading)
                        {
                            liveRect = slot.Rect;
                            break;
                        }
                    }
                    break;
                }
            }
        }

        if (liveRect is not { } rect || !rect.Contains(point))
            return;

        switch (button.Kind)
        {
            case DockPaneHost.ChromeButtonKind.Close:
                SetPaneVisible(paneId, false);
                break;

            case DockPaneHost.ChromeButtonKind.Float:
                FloatPane(paneId);
                break;

            case DockPaneHost.ChromeButtonKind.Dock:
                RedockFloatingPane(paneId);
                break;

            case DockPaneHost.ChromeButtonKind.Action:
                if (button.Action?.IsEnabled?.Invoke() != false)
                    button.Action?.OnPressed?.Invoke();
                break;
        }
    }

    private void RedockFloatingPane(string paneId)
    {
        if (!paneMap.TryGetValue(paneId, out DockPane? pane) || !pane.CanDock)
            return;

        DockSavedPlacement? prior = preFloatDockedPlacements.TryGetValue(paneId, out DockSavedPlacement? preFloat) && preFloat.Side != DockSide.Float
            ? preFloat.DeepClone()
            : layout.RememberedPlacements.TryGetValue(paneId, out DockSavedPlacement? saved) && saved.Side != DockSide.Float
                ? saved.DeepClone()
                : null;

        if (prior is not null)
        {
            RemovePaneFromTreeAndFloating(paneId);
            ReattachContentToWorkspace(pane);
            layout.Visibility[paneId] = true;
            RestorePaneFromSavedPlacement(pane, prior, allowExternal: false);
            preFloatDockedPlacements.Remove(paneId);
            SetActivePane(paneId);
            CaptureRememberedPlacement(paneId);
            ArrangeCurrentBounds();
            NotifyLayoutChanged();
            return;
        }

        DockSide targetSide = pane.DefaultSide == DockSide.Float ? DockSide.Left : pane.DefaultSide;
        DockPaneTo(paneId, targetSide, null, pane.DefaultRatio);
    }

    private static float ComputeAdjustedRatio(ArrangedSplitter splitter, float startRatio, float delta)
    {
        float usable = splitter.AvailableExtent;
        if (usable <= 0.0f)
            return ClampRatio(startRatio);

        float startExtent = ResolveSplitExtent(usable, startRatio, splitter.FirstMin, splitter.SecondMin);
        float targetExtent = startExtent + delta;
        if (splitter.FirstMin + splitter.SecondMin <= usable)
            targetExtent = Math.Clamp(targetExtent, splitter.FirstMin, usable - splitter.SecondMin);
        else
            targetExtent = Math.Clamp(targetExtent, usable * 0.1f, usable * 0.9f);

        return Math.Clamp(targetExtent / usable, 0.05f, 0.95f);
    }

    private void ResetDragState()
    {
        dragMode = DragMode.None;
        layoutDirtyDuringDrag = false;
        activeSplitter = null;
        pressedButton = default;
        pressedButtonPaneId = null;
        pressedButtonFloating = false;
        dragPaneId = null;
        activeDropTarget = null;
        activeDropTargetsCenterEdge = false;
        activeFloating = null;
        SyncDragOverlayVisibility();
    }
}
