using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// A shell-placed external dock zone (for example inside a sidebar column or bottom drawer) managed directly
/// by a <see cref="DockWorkspace"/> via <see cref="DockWorkspace.AttachZone"/>.
/// Inherits <see cref="DockPaneHost"/> so externally docked panes share the exact same header chrome, tabs,
/// actions, tooltips, splitter, and ambient surface adaptation as workspace-docked panes.
/// </summary>
public sealed class DockZoneHost : DockPaneHost
{
    private const float DRAG_THRESHOLD = 6.0f;

    private readonly List<DockPane> hostedPanes = [];
    private readonly List<string> hostedIds = [];
    private readonly List<TabSlot> tabs = [];
    private readonly List<ButtonSlot> buttons = [];

    private DockWorkspace? workspace;
    private string? activePaneId;
    private UIRect splitterVisualRect;
    private UIRect splitterHitRect;
    private UIRect headerRect;
    private UIRect subtitleRect;
    private UIRect bodyRect;
    private float titleMinX;
    private float titleMaxX;
    private int chromeRevision;

    private bool resizing;
    private Vector2 resizeStart;
    private bool pressingButton;
    private ButtonSlot pressedButton;
    private string? pressedButtonPaneId;
    private string? armedDragPaneId;
    private Vector2 dragStart;
    private bool draggingOut;

    public DockZoneHost(string zoneId, string label, DockSide previewSide = DockSide.Center)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(zoneId);
        ZoneId = zoneId;
        Label = string.IsNullOrWhiteSpace(label) ? zoneId : label;
        PreviewSide = previewSide;
        Visible = false;
    }

    /// <summary>Stable unique zone identifier persisted in <see cref="DockLayoutState.ExternalZones"/>.</summary>
    public string ZoneId { get; }

    /// <summary>Human-readable label shown on the drag-to-dock preview badge when hovering this zone.</summary>
    public string Label { get; set; }

    /// <summary>Side indicator displayed in the drop preview badge.</summary>
    public DockSide PreviewSide { get; set; }

    /// <summary>
    /// Optional edge along which this zone renders an interactive resize splitter via <see cref="UISplitterChrome"/>
    /// (for example <see cref="DockSide.Top"/> when docked below a sidebar panel).
    /// </summary>
    public DockSide? ResizeEdge { get; set; }

    /// <summary>
    /// Optional delegate supplying this zone's drop-target rectangle in module coordinates (used when the zone is
    /// currently collapsed/hidden so dragging a pane onto the sidebar or bottom drawer can still dock into it).
    /// </summary>
    public Func<UIRect>? DropBoundsProvider { get; set; }

    /// <summary>Raised during interactive drag of <see cref="ResizeEdge"/> with the delta in UI units (positive expands).</summary>
    public Action<float>? OnResizeDelta { get; set; }

    /// <summary>Raised whenever the number of hosted panes in this zone changes.</summary>
    public Action<int>? OnOccupancyChanged { get; set; }

    /// <summary>Number of panes currently hosted in this zone.</summary>
    public int PaneCount => hostedPanes.Count;

    /// <summary>True when at least one pane is docked in this zone.</summary>
    public bool HasPanes => hostedPanes.Count > 0;

    /// <summary>Ordered IDs of panes currently hosted in this zone.</summary>
    public IReadOnlyList<string> PaneIds => hostedIds;

    /// <summary>Active pane ID currently displayed by this zone, or null if empty.</summary>
    public string? ActivePaneId => activePaneId;

    /// <summary>Active <see cref="DockPane"/> currently displayed by this zone, or null if empty.</summary>
    public DockPane? ActivePane => FindPane(activePaneId);

    /// <summary>Workspace currently attached to this zone, or null if detached.</summary>
    public DockWorkspace? Workspace => workspace;

    protected override bool HitTestVisible => HasPanes;

    protected override bool ClipsChildren => true;

    internal UIRect ResolveDropBounds()
    {
        if (DropBoundsProvider is { } provider)
        {
            UIRect supplied = provider();
            if (!supplied.IsEmpty)
                return supplied;
        }
        return VisibleInHierarchy ? Bounds : default;
    }

    internal void AttachWorkspace(DockWorkspace? owner) => workspace = owner;

    internal bool AcceptPane(DockPane pane)
    {
        int existing = FindIndex(pane.Id);
        if (existing < 0)
        {
            hostedPanes.Add(pane);
            hostedIds.Add(pane.Id);
            pane.Changed += OnHostedPaneChanged;
        }

        if (pane.Content.Parent is { } prev && !ReferenceEquals(prev, this))
            prev.Remove(pane.Content);
        if (!ReferenceEquals(pane.Content.Parent, this))
            Add(pane.Content);

        activePaneId = pane.Id;
        SyncChildVisibility();
        Visible = hostedPanes.Count > 0;
        ArrangeCurrentBounds();
        chromeRevision++;
        OnOccupancyChanged?.Invoke(hostedPanes.Count);
        return true;
    }

    internal bool ReleasePane(string paneId)
    {
        int idx = FindIndex(paneId);
        if (idx < 0)
            return false;

        DockPane pane = hostedPanes[idx];
        pane.Changed -= OnHostedPaneChanged;
        hostedPanes.RemoveAt(idx);
        hostedIds.RemoveAt(idx);

        if (ReferenceEquals(pane.Content.Parent, this))
            Remove(pane.Content);

        if (string.Equals(activePaneId, paneId, StringComparison.Ordinal))
            activePaneId = hostedPanes.Count > 0 ? hostedPanes[Math.Min(idx, hostedPanes.Count - 1)].Id : null;

        SyncChildVisibility();
        Visible = hostedPanes.Count > 0;
        ArrangeCurrentBounds();
        chromeRevision++;
        OnOccupancyChanged?.Invoke(hostedPanes.Count);
        return true;
    }

    internal void ActivatePane(string paneId)
    {
        if (FindIndex(paneId) < 0)
            return;

        if (!string.Equals(activePaneId, paneId, StringComparison.Ordinal))
        {
            activePaneId = paneId;
            SyncChildVisibility();
            ArrangeCurrentBounds();
            chromeRevision++;
        }
    }

    internal void ReleaseAllPanes(Action<DockPane> onReleased)
    {
        if (hostedPanes.Count == 0)
            return;

        DockPane[] snapshot = [.. hostedPanes];
        for (int i = 0; i < snapshot.Length; i++)
            snapshot[i].Changed -= OnHostedPaneChanged;

        hostedPanes.Clear();
        hostedIds.Clear();
        activePaneId = null;

        for (int i = 0; i < snapshot.Length; i++)
        {
            if (ReferenceEquals(snapshot[i].Content.Parent, this))
                Remove(snapshot[i].Content);
            onReleased(snapshot[i]);
        }

        Visible = false;
        chromeRevision++;
        OnOccupancyChanged?.Invoke(0);
    }

    private void OnHostedPaneChanged()
    {
        chromeRevision++;
        ArrangeCurrentBounds();
    }

    private void SyncChildVisibility()
    {
        for (int i = 0; i < hostedPanes.Count; i++)
            hostedPanes[i].Content.Visible = string.Equals(hostedPanes[i].Id, activePaneId, StringComparison.Ordinal);
    }

    private int FindIndex(string? id)
    {
        if (string.IsNullOrEmpty(id))
            return -1;
        for (int i = 0; i < hostedPanes.Count; i++)
        {
            if (string.Equals(hostedPanes[i].Id, id, StringComparison.Ordinal))
                return i;
        }
        return -1;
    }

    private DockPane? FindPane(string? id)
    {
        int idx = FindIndex(id);
        return idx >= 0 ? hostedPanes[idx] : null;
    }

    private void ArrangeCurrentBounds()
    {
        if (Bounds.Width > 0.0f && Bounds.Height > 0.0f)
            Arrange(Bounds.Shrink(Padding));
    }

    protected override void Arrange(UIRect content)
    {
        splitterVisualRect = default;
        splitterHitRect = default;
        headerRect = default;
        subtitleRect = default;
        bodyRect = default;
        tabs.Clear();
        buttons.Clear();

        if (!HasPanes || content.Width <= 0.0f || content.Height <= 0.0f)
            return;

        UISkin? skin = Module?.Compositor.Skin;
        float hitThickness = skin is not null ? skin.Tokens.Metrics.SplitterHit : 8.0f;
        float seamThickness = skin is not null ? MathF.Max(1.0f, skin.Tokens.Metrics.SplitterSize) : 1.0f;

        UIRect inner = content;
        if (ResizeEdge is { } edge && OnResizeDelta is not null)
        {
            switch (edge)
            {
                case DockSide.Top:
                    splitterVisualRect = new UIRect(new Vector2(content.Min.X, content.Max.Y - seamThickness), content.Max);
                    splitterHitRect = new UIRect(new Vector2(content.Min.X, content.Max.Y - hitThickness), content.Max);
                    inner = new UIRect(content.Min, new Vector2(content.Max.X, MathF.Max(content.Min.Y, content.Max.Y - seamThickness)));
                    break;
                case DockSide.Bottom:
                    splitterVisualRect = new UIRect(content.Min, new Vector2(content.Max.X, content.Min.Y + seamThickness));
                    splitterHitRect = new UIRect(content.Min, new Vector2(content.Max.X, content.Min.Y + hitThickness));
                    inner = new UIRect(new Vector2(content.Min.X, MathF.Min(content.Max.Y, content.Min.Y + seamThickness)), content.Max);
                    break;
                case DockSide.Left:
                    splitterVisualRect = new UIRect(content.Min, new Vector2(content.Min.X + seamThickness, content.Max.Y));
                    splitterHitRect = new UIRect(content.Min, new Vector2(content.Min.X + hitThickness, content.Max.Y));
                    inner = new UIRect(new Vector2(MathF.Min(content.Max.X, content.Min.X + seamThickness), content.Min.Y), content.Max);
                    break;
                case DockSide.Right:
                    splitterVisualRect = new UIRect(new Vector2(content.Max.X - seamThickness, content.Min.Y), content.Max);
                    splitterHitRect = new UIRect(new Vector2(content.Max.X - hitThickness, content.Min.Y), content.Max);
                    inner = new UIRect(content.Min, new Vector2(MathF.Max(content.Min.X, content.Max.X - seamThickness), content.Max.Y));
                    break;
            }
        }

        DockPane? active = ActivePane ?? hostedPanes[0];
        activePaneId = active.Id;

        float headerH = MathF.Min(EffectiveHeaderHeight(skin, HeaderHeight), MathF.Max(20.0f, inner.Height));
        headerRect = new UIRect(new Vector2(inner.Min.X, inner.Max.Y - headerH), inner.Max);

        float subH = MathF.Min(EffectiveSubtitleHeight(active), MathF.Max(0.0f, headerRect.Min.Y - inner.Min.Y));
        subtitleRect = subH > 0.0f
            ? new UIRect(new Vector2(inner.Min.X, headerRect.Min.Y - subH), new Vector2(inner.Max.X, headerRect.Min.Y))
            : default;

        float bodyTop = subH > 0.0f ? subtitleRect.Min.Y : headerRect.Min.Y;
        bodyRect = new UIRect(inner.Min, new Vector2(inner.Max.X, MathF.Max(inner.Min.Y, bodyTop)));

        BuildHeaderChrome(headerRect, active, hostedIds, isFloating: false, skin, buttons, tabs, out titleMinX, out titleMaxX, FindPane, Resolve);

        if (bodyRect.Width > 0.0f && bodyRect.Height > 0.0f)
            active.Content.ArrangeTree(bodyRect);
    }

    protected override void Update(float dt)
    {
        if (!HasPanes || Module is not { } mod)
        {
            Tooltip = string.Empty;
            return;
        }

        Vector2 pointer = mod.ToLocal(mod.Compositor.Pointer.Position);
        Tooltip = IsHovered && headerRect.Contains(pointer)
            ? ResolveButtonTooltip(buttons, pointer)
            : string.Empty;
    }

    internal override UIComponent? HitTest(Vector2 point, Vector2 moved = default)
    {
        if (!Visible || !HasPanes || IsOnHiddenLayer)
            return null;

        Vector2 drawn = Module?.Compositor.DrawnMove(this) ?? Vector2.Zero;
        point -= drawn - moved;

        if (!Bounds.Contains(point))
            return null;

        if (!splitterHitRect.IsEmpty && splitterHitRect.Contains(point))
            return this;

        if (headerRect.Contains(point) || (!subtitleRect.IsEmpty && subtitleRect.Contains(point)))
            return this;

        if (ActivePane is { } active && bodyRect.Contains(point) && active.Content.HitTest(point, drawn) is { } childHit)
            return childHit;

        return this;
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        resizing = false;
        pressingButton = false;
        armedDragPaneId = null;
        draggingOut = false;

        if (!splitterHitRect.IsEmpty && splitterHitRect.Contains(point) && OnResizeDelta is not null)
        {
            resizing = true;
            resizeStart = point;
            return;
        }

        if (!headerRect.Contains(point))
            return;

        DockPane? active = ActivePane;
        if (active is not null && TryFindButton(buttons, point, out ButtonSlot btn))
        {
            pressingButton = true;
            pressedButton = btn;
            pressedButtonPaneId = active.Id;
            return;
        }

        string? hitPaneId = active?.Id;
        for (int i = 0; i < tabs.Count; i++)
        {
            if (tabs[i].Rect.Contains(point))
            {
                hitPaneId = tabs[i].PaneId;
                break;
            }
        }

        if (hitPaneId is null)
            return;

        ActivatePane(hitPaneId);
        workspace?.NotifyExternalPaneActivated(hitPaneId);

        DockPane? hitPane = FindPane(hitPaneId);
        if (workspace is not null && hitPane is not null && (hitPane.CanDock || hitPane.CanFloat))
        {
            armedDragPaneId = hitPaneId;
            dragStart = point;
        }
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        if (resizing && OnResizeDelta is not null && ResizeEdge is { } edge)
        {
            float delta = edge switch
            {
                DockSide.Top => point.Y - resizeStart.Y,
                DockSide.Bottom => resizeStart.Y - point.Y,
                DockSide.Left => resizeStart.X - point.X,
                DockSide.Right => point.X - resizeStart.X,
                _ => 0.0f
            };
            resizeStart = point;
            if (MathF.Abs(delta) > 0.01f)
                OnResizeDelta(delta);
            return;
        }

        if (armedDragPaneId is null || workspace is null)
            return;

        if (!draggingOut)
        {
            if (Vector2.Distance(point, dragStart) < DRAG_THRESHOLD)
                return;

            draggingOut = workspace.BeginExternalPaneDrag(armedDragPaneId, point);
            return;
        }

        workspace.UpdateExternalPaneDrag(point);
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (resizing)
        {
            resizing = false;
            return;
        }

        if (pressingButton && pressedButtonPaneId is not null)
        {
            pressingButton = false;
            if (pressedButton.Rect.Contains(point))
            {
                switch (pressedButton.Kind)
                {
                    case ChromeButtonKind.Close:
                        workspace?.SetPaneVisible(pressedButtonPaneId, false);
                        break;
                    case ChromeButtonKind.Float:
                        workspace?.FloatPane(pressedButtonPaneId);
                        break;
                    case ChromeButtonKind.Dock:
                        workspace?.RedockExternalPane(pressedButtonPaneId);
                        break;
                    case ChromeButtonKind.Action:
                        pressedButton.Action?.OnPressed?.Invoke();
                        chromeRevision++;
                        break;
                }
            }
            pressedButtonPaneId = null;
            return;
        }

        if (draggingOut && workspace is not null)
            workspace.EndExternalPaneDrag(point);

        armedDragPaneId = null;
        draggingOut = false;
    }

    protected override void Paint(UIDrawList list)
    {
        if (!HasPanes)
            return;

        UISkin skin = list.Skin;
        UISurfaceContext hostCtx = ResolveSurfaceContext(skin);
        DockChromeStyle style = ResolveChromeStyle(Chrome, skin, in hostCtx);
        Vector2 pointer = Module is { } mod ? mod.ToLocal(mod.Compositor.Pointer.Position) : default;

        bool isActiveGroup = workspace is not null && string.Equals(workspace.ActivePaneId, activePaneId, StringComparison.Ordinal);

        PaintGroupChrome(
            list,
            skin,
            style,
            in hostCtx,
            Bounds,
            headerRect,
            subtitleRect,
            ActivePane,
            activePaneId,
            FindPane,
            Resolve,
            tabs,
            buttons,
            titleMinX,
            titleMaxX,
            isActiveGroup,
            IsHovered,
            IsPressed,
            pointer);

        if (!splitterVisualRect.IsEmpty && ResizeEdge is { } edge)
        {
            bool verticalLine = edge is DockSide.Left or DockSide.Right;
            bool splitHovered = resizing || (IsHovered && splitterHitRect.Contains(pointer));
            UISplitterChrome.Paint(
                list,
                splitterVisualRect,
                verticalLine,
                splitHovered,
                resizing,
                drawIdleHairline: style != DockChromeStyle.Carded);
        }
    }

    protected override void PaintChildren(UIDrawList list)
    {
        if (!HasPanes || ActivePane is not { } active || bodyRect.Width <= 0.0f || bodyRect.Height <= 0.0f)
            return;

        list.PushClip(bodyRect);
        active.Content.PaintTree(list);
        list.PopClip();
    }
}
