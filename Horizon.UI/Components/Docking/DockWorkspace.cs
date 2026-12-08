using System.Numerics;

using Horizon.HIDL.Runtime;
using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// General-purpose dockable and floatable panel workspace with interactive splitters, tabbed dock groups,
/// drag-to-dock overlays, remembered per-pane visibility placement, and NativeAOT-safe layout persistence.
/// </summary>
public partial class DockWorkspace : UIComponent
{
    internal const float WORKSPACE_EDGE_MARGIN = 16.0f;
    internal const float EDGE_FRACTION = 0.25f;
    internal const float DRAG_THRESHOLD = 6.0f;
    internal const float FLOAT_GRIP = 14.0f;

    private readonly List<DockPane> panes = [];
    private readonly Dictionary<string, DockPane> paneMap = new(StringComparer.Ordinal);
    private readonly Dictionary<string, DockSavedPlacement> preFloatDockedPlacements = new(StringComparer.Ordinal);
    private readonly List<DockZoneHost> attachedZones = [];
    private readonly Dictionary<string, DockZoneHost> attachedZoneMap = new(StringComparer.Ordinal);
    private readonly DockLayoutState layout = new();

    private UIComponent? centerContent;
    private UIComponent? dragOverlayHost;
    private DockDragOverlay? dragOverlay;
    private readonly List<DockDragOverlay> createdOverlays = [];
    private IRuntimeValue? layoutChangedHandler, visibilityChangedHandler, activeChangedHandler;

    /// <summary>Optional primary center component anchored inside the center slot surrounded by docked tool panes.</summary>
    public UIComponent? CenterContent
    {
        get => centerContent;
        set
        {
            if (ReferenceEquals(centerContent, value))
                return;

            UIComponent? previous = centerContent;
            centerContent = value;

            if (previous is not null && !IsOwnedByRegisteredPane(previous) && previous.Parent == this)
                Remove(previous);

            if (value is not null && value.Parent != this)
                Add(value);

            if (value is not null)
                EnsureCenterSlotExists();

            ArrangeCurrentBounds();
        }
    }

    /// <summary>All panes currently registered in this workspace, in registration order.</summary>
    public IReadOnlyList<DockPane> Panes => panes;

    /// <summary>External shell-placed <see cref="DockZoneHost"/>s attached to this workspace.</summary>
    public IReadOnlyList<DockZoneHost> AttachedZones => attachedZones;

    /// <summary>Visual chrome mode; <see cref="DockChromeStyle.Auto"/> adapts to the enclosing <see cref="UISurfaceContext"/> and skin.</summary>
    public DockChromeStyle Chrome { get; set; } = DockChromeStyle.Auto;

    /// <summary>Optional explicit header height override; defaults to <see cref="UISkinMetrics.PaneHeaderHeight"/>.</summary>
    public float? HeaderHeight { get; set; }

    /// <summary>Optional explicit splitter thickness override; defaults to <see cref="UISkinMetrics.SplitterSize"/> (or card gutters when carded).</summary>
    public float? SplitterSize { get; set; }

    /// <summary>Raised when split ratios, docking structure, floating geometry, tabs, or visibility change.</summary>
    public Action<DockLayoutState>? OnLayoutChanged { get; set; }

    /// <summary>Raised whenever a pane becomes visible or hidden.</summary>
    public Action<string, bool>? OnPaneVisibilityChanged { get; set; }

    /// <summary>Raised when a pane becomes active or gains focus.</summary>
    public Action<string>? OnActivePaneChanged { get; set; }

    /// <summary>Currently active/focused pane ID, or null if none.</summary>
    public string? ActivePaneId { get; private set; }

    /// <summary>Attaches a shell-placed <see cref="DockZoneHost"/> so this workspace owns docking panes into and out of it.</summary>
    public void AttachZone(DockZoneHost zone)
    {
        ArgumentNullException.ThrowIfNull(zone);
        if (attachedZoneMap.TryGetValue(zone.ZoneId, out DockZoneHost? existing))
        {
            if (ReferenceEquals(existing, zone))
                return;
            DetachZone(existing);
        }

        attachedZones.Add(zone);
        attachedZoneMap[zone.ZoneId] = zone;
        zone.AttachWorkspace(this);
    }

    /// <summary>Detaches a previously attached <see cref="DockZoneHost"/> and returns any panes it hosted to this workspace.</summary>
    public bool DetachZone(DockZoneHost zone)
    {
        ArgumentNullException.ThrowIfNull(zone);
        if (!attachedZoneMap.Remove(zone.ZoneId, out DockZoneHost? existing) || !ReferenceEquals(existing, zone))
            return false;

        attachedZones.Remove(zone);
        zone.ReleaseAllPanes(pane =>
        {
            layout.ExternalZones.Remove(pane.Id);
            ReattachContentToWorkspace(pane);
        });
        zone.AttachWorkspace(null);
        return true;
    }

    /// <summary>Returns the attached <see cref="DockZoneHost"/> for <paramref name="zoneId"/>, or null if none.</summary>
    public DockZoneHost? GetAttachedZone(string zoneId) =>
        !string.IsNullOrWhiteSpace(zoneId) && attachedZoneMap.TryGetValue(zoneId, out DockZoneHost? zone) ? zone : null;

    internal float EffectiveHeaderHeight => DockPaneHost.EffectiveHeaderHeight(Module?.Compositor.Skin, HeaderHeight);

    internal float EffectiveSplitterSize
    {
        get
        {
            if (SplitterSize is { } explicitSize and > 0.0f)
                return explicitSize;

            if (Module?.Compositor.Skin is not { } skin)
                return 1.0f;

            UISurfaceContext hostCtx = ResolveSurfaceContext(skin);
            DockChromeStyle style = DockPaneHost.ResolveChromeStyle(Chrome, skin, in hostCtx);
            return style == DockChromeStyle.Carded
                ? MathF.Max(2.0f, skin.Tokens.Metrics.CardInset * 2.0f)
                : MathF.Max(1.0f, skin.Tokens.Metrics.SplitterSize);
        }
    }

    internal float EffectiveSplitterHit =>
        Module?.Compositor.Skin is { } skin ? MathF.Max(6.0f, skin.Tokens.Metrics.SplitterHit) : 8.0f;

    internal void NotifyExternalPaneActivated(string paneId) => SetActivePane(paneId);

    internal void RedockExternalPane(string paneId) => RedockFloatingPane(paneId);

    /// <summary>
    /// Optional top-level host container (for example an unclipped window overlay layer) that receives
    /// this workspace's live drag-to-dock preview and ghost pill so cross-region drags render across the entire module.
    /// </summary>
    public UIComponent? DragOverlayHost
    {
        get => dragOverlayHost;
        set
        {
            if (ReferenceEquals(dragOverlayHost, value))
                return;

            if (dragOverlay is not null && dragOverlay.Parent == dragOverlayHost)
                dragOverlayHost?.Remove(dragOverlay);

            dragOverlayHost = value;
            if (value is not null)
            {
                dragOverlay ??= CreateDragOverlayInternal();
                if (dragOverlay.Parent != value)
                    value.Add(dragOverlay);
            }
        }
    }

    /// <summary>
    /// Creates an unclipped overlay component that renders this workspace's live drag preview and ghost pill
    /// inside an outer host container (or use <see cref="DragOverlayHost"/> for automatic attachment).
    /// </summary>
    public UIComponent CreateDragOverlay() => CreateDragOverlayInternal();

    protected override bool HitTestVisible => true;

    protected override bool ClipsChildren => true;

    protected internal override bool ShowsChild(UIComponent child)
    {
        if (ReferenceEquals(child, centerContent))
            return arrangedCenterRect is { Width: > 0.0f, Height: > 0.0f };

        for (int i = 0; i < arrangedDocked.Count; i++)
        {
            if (arrangedDocked[i].ActivePane is { } active && ReferenceEquals(active.Content, child))
                return arrangedDocked[i].BodyRect is { Width: > 0.0f, Height: > 0.0f };
        }

        for (int i = 0; i < arrangedFloating.Count; i++)
        {
            if (ReferenceEquals(arrangedFloating[i].Pane.Content, child))
                return true;
        }

        return false;
    }

    protected internal override bool MeasuresChild(UIComponent child) => ShowsChild(child);

    /// <summary>Registers a dockable/floatable pane and places it using its default or previously loaded layout state.</summary>
    public void RegisterPane(DockPane pane)
    {
        ArgumentNullException.ThrowIfNull(pane);
        ArgumentException.ThrowIfNullOrWhiteSpace(pane.Id);
        ArgumentNullException.ThrowIfNull(pane.Content);

        if (paneMap.ContainsKey(pane.Id))
            throw new ArgumentException($"A pane with ID '{pane.Id}' is already registered.", nameof(pane));

        panes.Add(pane);
        paneMap[pane.Id] = pane;
        pane.Changed += OnRegisteredPaneChanged;
        if (pane.Content.Parent != this)
            Add(pane.Content);

        PlaceRegisteredPaneIfMissing(pane);
        ArrangeCurrentBounds();
    }

    private void OnRegisteredPaneChanged() => ArrangeCurrentBounds();

    /// <summary>Removes a previously registered pane and collapses its slot cleanly.</summary>
    public bool UnregisterPane(string id)
    {
        if (string.IsNullOrWhiteSpace(id) || !paneMap.Remove(id, out DockPane? pane))
            return false;

        pane.Changed -= OnRegisteredPaneChanged;
        if (layout.ExternalZones.Remove(id, out string? externalZoneId))
            ReleaseFromExternalZone(pane, externalZoneId);

        panes.Remove(pane);
        RemovePaneFromTreeAndFloating(id);
        layout.Visibility.Remove(id);
        layout.RememberedPlacements.Remove(id);
        preFloatDockedPlacements.Remove(id);

        if (ActivePaneId == id)
            ActivePaneId = null;

        if (!ReferenceEquals(pane.Content, centerContent) && pane.Content.Parent == this)
            Remove(pane.Content);

        ArrangeCurrentBounds();
        NotifyLayoutChanged();
        return true;
    }

    /// <summary>Looks up a registered pane by ID.</summary>
    public DockPane? GetPane(string id) =>
        !string.IsNullOrWhiteSpace(id) && paneMap.TryGetValue(id, out DockPane? pane) ? pane : null;

    /// <summary>Returns whether a registered pane is currently visible.</summary>
    public bool IsPaneVisible(string id) =>
        paneMap.ContainsKey(id) && layout.Visibility.TryGetValue(id, out bool visible) && visible;

    /// <summary>Toggles a pane between shown and hidden while preserving its placement.</summary>
    public void TogglePane(string id)
    {
        if (!paneMap.ContainsKey(id))
            return;

        SetPaneVisible(id, !IsPaneVisible(id));
    }

    /// <summary>Shows or hides a pane, remembering and restoring its exact dock or floating placement.</summary>
    public void SetPaneVisible(string id, bool visible)
    {
        if (!paneMap.TryGetValue(id, out DockPane? pane))
            return;

        bool wasVisible = IsPaneVisible(id);
        if (wasVisible == visible && (visible ? IsPaneInLayout(id) : !IsPaneInLayout(id)))
            return;

        if (!visible)
        {
            CaptureRememberedPlacement(id);
            RemovePaneFromTreeAndFloating(id);
            layout.Visibility[id] = false;
            if (ActivePaneId == id)
                ActivePaneId = null;
        }
        else
        {
            layout.Visibility[id] = true;
            if (!IsPaneInLayout(id))
                RestorePaneFromPlacement(pane);
            SetActivePane(id);
        }

        if (pane.Content.Parent != this)
            pane.Content.Visible = visible;

        ArrangeCurrentBounds();
        pane.OnVisibilityChanged?.Invoke(visible);
        OnPaneVisibilityChanged?.Invoke(id, visible);
        InvokeScript(visibilityChangedHandler, new StringValue(id), Values.Bool(visible));
        NotifyLayoutChanged();
    }

    /// <summary>Shows (if hidden), activates/brings to front, and focuses <paramref name="id"/>.</summary>
    public void FocusPane(string id)
    {
        if (!paneMap.TryGetValue(id, out DockPane? pane))
            return;

        if (!IsPaneVisible(id))
            SetPaneVisible(id, true);

        if (FindTabGroupContaining(layout.Root, id) is { } group)
            group.ActivePaneId = id;
        else if (layout.ExternalZones.TryGetValue(id, out string? extZoneId) && attachedZoneMap.TryGetValue(extZoneId, out DockZoneHost? extZone))
            extZone.ActivatePane(id);

        BringFloatingToFront(id);
        SetActivePane(id);
        ArrangeCurrentBounds();

        if (Module is not null && pane.Content.EnabledInHierarchy)
            pane.Content.Focus();
    }

    /// <summary>Docks <paramref name="paneId"/> onto <paramref name="side"/> relative to <paramref name="targetPaneId"/> or workspace root.</summary>
    public void DockPaneTo(string paneId, DockSide side, string? targetPaneId = null, float ratio = 0.24f)
    {
        if (!paneMap.TryGetValue(paneId, out DockPane? pane))
            return;

        if (side == DockSide.Float)
        {
            FloatPane(paneId);
            return;
        }

        if (!pane.CanDock)
            return;

        bool wasVisible = IsPaneVisible(paneId);
        RemovePaneFromTreeAndFloating(paneId);
        layout.Visibility[paneId] = true;

        DockTabGroupNode? targetGroup = targetPaneId is not null ? FindTabGroupContaining(layout.Root, targetPaneId) : null;
        if (side == DockSide.Center)
        {
            if (targetGroup is not null && !targetGroup.IsCenterSlot)
                AddPaneToTabGroup(targetGroup, paneId, makeActive: true);
            else if (FindFirstDockGroup(layout.Root) is { } existingGroup)
                AddPaneToTabGroup(existingGroup, paneId, makeActive: true);
            else
                DockPaneAtRoot(paneId, DockSide.Left, ratio);
        }
        else if (targetGroup is not null)
        {
            SplitGroupWithPane(targetGroup, paneId, side, ratio);
        }
        else
        {
            DockPaneAtRoot(paneId, side, ratio);
        }

        SetActivePane(paneId);
        CaptureRememberedPlacement(paneId);
        ArrangeCurrentBounds();

        if (!wasVisible)
        {
            pane.OnVisibilityChanged?.Invoke(true);
            OnPaneVisibilityChanged?.Invoke(paneId, true);
            InvokeScript(visibilityChangedHandler, new StringValue(paneId), Values.True);
        }

        NotifyLayoutChanged();
    }

    /// <summary>Detaches <paramref name="paneId"/> into a floating window with optional explicit bounds.</summary>
    public void FloatPane(string paneId, UIRect? bounds = null)
    {
        if (!paneMap.TryGetValue(paneId, out DockPane? pane) || !pane.CanFloat)
            return;

        bool wasVisible = IsPaneVisible(paneId);
        // Preserve the pane's docked tree placement BEFORE detaching so clicking Dock restores it to its exact split/tab.
        if (FindTabGroupContaining(layout.Root, paneId) is not null)
        {
            CaptureRememberedPlacement(paneId);
            if (layout.RememberedPlacements.TryGetValue(paneId, out DockSavedPlacement? dockedPrior) && dockedPrior.Side != DockSide.Float)
                preFloatDockedPlacements[paneId] = dockedPrior.DeepClone();
        }

        DockFloatingState? rememberedFloat = layout.RememberedPlacements.TryGetValue(paneId, out DockSavedPlacement? saved)
            ? saved.FloatingBounds
            : null;

        RemovePaneFromTreeAndFloating(paneId);
        layout.Visibility[paneId] = true;

        DockFloatingState floating = CreateFloatingState(pane, bounds, rememberedFloat);
        layout.Floating.Add(floating);
        ClampFloatingState(floating, pane);

        SetActivePane(paneId);
        CaptureRememberedPlacement(paneId);
        ArrangeCurrentBounds();

        if (!wasVisible)
        {
            pane.OnVisibilityChanged?.Invoke(true);
            OnPaneVisibilityChanged?.Invoke(paneId, true);
            InvokeScript(visibilityChangedHandler, new StringValue(paneId), Values.True);
        }

        NotifyLayoutChanged();
    }

    /// <summary>Captures an independent snapshot of the current layout tree, floating panes, visibility, and remembered placements.</summary>
    public DockLayoutState CaptureLayout() => layout.DeepClone();

    /// <summary>Returns whether <paramref name="paneId"/> is currently hosted inside an external dock zone.</summary>
    public bool IsExternallyDocked(string paneId) =>
        !string.IsNullOrWhiteSpace(paneId) && layout.ExternalZones.ContainsKey(paneId);

    /// <summary>Returns the external zone ID currently hosting <paramref name="paneId"/>, or null if docked/floating internally or hidden.</summary>
    public string? GetExternalZone(string paneId) =>
        !string.IsNullOrWhiteSpace(paneId) && layout.ExternalZones.TryGetValue(paneId, out string? zoneId) ? zoneId : null;

    /// <summary>Moves <paramref name="paneId"/> into an attached external <see cref="DockZoneHost"/>.</summary>
    public bool DockPaneToExternalZone(string paneId, string zoneId)
    {
        if (string.IsNullOrWhiteSpace(paneId) || string.IsNullOrWhiteSpace(zoneId))
            return false;
        if (!paneMap.TryGetValue(paneId, out DockPane? pane) || !pane.CanDock)
            return false;
        if (!attachedZoneMap.TryGetValue(zoneId, out DockZoneHost? targetZone))
            return false;

        if (layout.ExternalZones.TryGetValue(paneId, out string? currentZone) &&
            string.Equals(currentZone, zoneId, StringComparison.Ordinal))
        {
            layout.Visibility[paneId] = true;
            targetZone.ActivatePane(paneId);
            SetActivePane(paneId);
            return true;
        }

        bool wasVisible = IsPaneVisible(paneId);
        if (currentZone is not null)
        {
            layout.ExternalZones.Remove(paneId);
            ReleaseFromExternalZone(pane, currentZone);
        }

        DetachContentFromCurrentParent(pane);

        if (!targetZone.AcceptPane(pane))
        {
            if (currentZone is not null && attachedZoneMap.TryGetValue(currentZone, out DockZoneHost? prevZone) && prevZone.AcceptPane(pane))
                layout.ExternalZones[paneId] = currentZone;
            else
                ReattachContentToWorkspace(pane);

            ArrangeCurrentBounds();
            return false;
        }

        RemovePaneFromTreeAndFloating(paneId);
        layout.ExternalZones[paneId] = zoneId;
        layout.Visibility[paneId] = true;
        SetActivePane(paneId);
        CaptureRememberedPlacement(paneId);
        ArrangeCurrentBounds();

        if (!wasVisible)
        {
            pane.OnVisibilityChanged?.Invoke(true);
            OnPaneVisibilityChanged?.Invoke(paneId, true);
            InvokeScript(visibilityChangedHandler, new StringValue(paneId), Values.True);
        }

        NotifyLayoutChanged();
        return true;
    }

    /// <summary>Applies a previously captured or deserialized layout, gracefully handling unknown or newly added panes.</summary>
    public void ApplyLayout(DockLayoutState state)
    {
        ArgumentNullException.ThrowIfNull(state);

        Dictionary<string, bool> previousVisibility = new(layout.Visibility, StringComparer.Ordinal);
        Dictionary<string, string> previousExternalZones = new(layout.ExternalZones, StringComparer.Ordinal);
        DockLayoutState sanitized = SanitizeIncomingState(state);

        foreach (var (paneId, oldZoneId) in previousExternalZones)
        {
            if (!sanitized.ExternalZones.TryGetValue(paneId, out string? newZoneId) ||
                !string.Equals(oldZoneId, newZoneId, StringComparison.Ordinal))
            {
                if (paneMap.TryGetValue(paneId, out DockPane? oldPane))
                {
                    ReleaseFromExternalZone(oldPane, oldZoneId);
                    ReattachContentToWorkspace(oldPane);
                }
            }
        }

        layout.Version = DockLayoutState.CURRENT_VERSION;
        layout.Root = sanitized.Root;
        layout.Floating.Clear();
        layout.Floating.AddRange(sanitized.Floating);
        layout.ExternalZones.Clear();
        layout.Visibility.Clear();
        foreach (var (k, v) in sanitized.Visibility)
            layout.Visibility[k] = v;
        layout.RememberedPlacements.Clear();
        preFloatDockedPlacements.Clear();
        foreach (var (k, v) in sanitized.RememberedPlacements)
            layout.RememberedPlacements[k] = v;

        foreach (var (paneId, newZoneId) in sanitized.ExternalZones)
        {
            if (!paneMap.TryGetValue(paneId, out DockPane? extPane) || !extPane.CanDock)
                continue;

            bool keptSameZone = previousExternalZones.TryGetValue(paneId, out string? oldZoneId) &&
                string.Equals(oldZoneId, newZoneId, StringComparison.Ordinal);

            if (keptSameZone || TryAcceptExternalZone(extPane, newZoneId))
            {
                layout.ExternalZones[paneId] = newZoneId;
                layout.Visibility[paneId] = true;
            }
            else
            {
                ReattachContentToWorkspace(extPane);
            }
        }

        if (centerContent is not null)
            EnsureCenterSlotExists();

        foreach (DockPane pane in panes)
            PlaceRegisteredPaneIfMissing(pane);

        ClampAllFloatingToWorkspace();
        ArrangeCurrentBounds();

        foreach (DockPane pane in panes)
        {
            bool nowVisible = IsPaneVisible(pane.Id);
            bool prevVisible = previousVisibility.TryGetValue(pane.Id, out bool pv) && pv;
            if (nowVisible != prevVisible)
            {
                pane.OnVisibilityChanged?.Invoke(nowVisible);
                OnPaneVisibilityChanged?.Invoke(pane.Id, nowVisible);
                InvokeScript(visibilityChangedHandler, new StringValue(pane.Id), Values.Bool(nowVisible));
            }
        }

        NotifyLayoutChanged();
    }

    /// <summary>Serializes the current layout state into JSON.</summary>
    public string SaveLayoutJson() => DockLayoutSerializer.Serialize(CaptureLayout());

    /// <summary>Deserializes and applies <paramref name="json"/>; returns false without altering layout if malformed.</summary>
    public bool LoadLayoutJson(string json)
    {
        if (DockLayoutSerializer.Deserialize(json) is not { } parsed)
            return false;

        ApplyLayout(parsed);
        return true;
    }

    /// <summary>Resets all registered panes back to their default docking sides, ratios, float sizes, and visibility.</summary>
    public void ResetLayout()
    {
        Dictionary<string, bool> previousVisibility = new(layout.Visibility, StringComparer.Ordinal);
        DetachAllExternalPanes();
        layout.Root = centerContent is not null ? new DockTabGroupNode { IsCenterSlot = true } : null;
        layout.Floating.Clear();
        layout.ExternalZones.Clear();
        layout.Visibility.Clear();
        layout.RememberedPlacements.Clear();
        preFloatDockedPlacements.Clear();

        foreach (DockPane pane in panes)
            PlaceRegisteredPaneIfMissing(pane);

        ArrangeCurrentBounds();

        foreach (DockPane pane in panes)
        {
            bool nowVisible = IsPaneVisible(pane.Id);
            bool prevVisible = previousVisibility.TryGetValue(pane.Id, out bool pv) && pv;
            if (nowVisible != prevVisible)
            {
                pane.OnVisibilityChanged?.Invoke(nowVisible);
                OnPaneVisibilityChanged?.Invoke(pane.Id, nowVisible);
                InvokeScript(visibilityChangedHandler, new StringValue(pane.Id), Values.Bool(nowVisible));
            }
        }

        NotifyLayoutChanged();
    }

    protected override bool TrySetScriptProperty(string name, IRuntimeValue value)
    {
        switch (name)
        {
            case "header_height": HeaderHeight = MathF.Max(18.0f, UIScript.ToNumber(value, name)); return true;
            case "splitter_size": SplitterSize = Math.Clamp(UIScript.ToNumber(value, name), 1.0f, 16.0f); return true;
            case "chrome": Chrome = UIScript.ToEnum<DockChromeStyle>(value, name); return true;
            case "on_layout_changed": layoutChangedHandler = value; return true;
            case "on_visibility_changed": visibilityChangedHandler = value; return true;
            case "on_active_changed": activeChangedHandler = value; return true;
            default: return base.TrySetScriptProperty(name, value);
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("header_height", () => EffectiveHeaderHeight, value => HeaderHeight = MathF.Max(18.0f, value));
        Expose("splitter_size", () => EffectiveSplitterSize, value => SplitterSize = Math.Clamp(value, 1.0f, 16.0f));
        Expose("chrome", () => UIScript.FromEnum(Chrome), value => Chrome = UIScript.ToEnum<DockChromeStyle>(value, "chrome"));
        Expose("on_layout_changed", () => layoutChangedHandler ?? Values.Null, value => layoutChangedHandler = value);
        Expose("on_visibility_changed", () => visibilityChangedHandler ?? Values.Null, value => visibilityChangedHandler = value);
        Expose("on_active_changed", () => activeChangedHandler ?? Values.Null, value => activeChangedHandler = value);
    }

    private void SetActivePane(string? paneId)
    {
        if (ActivePaneId == paneId)
            return;

        ActivePaneId = paneId;
        if (paneId is not null)
        {
            OnActivePaneChanged?.Invoke(paneId);
            InvokeScript(activeChangedHandler, new StringValue(paneId));
        }
    }

    private void NotifyLayoutChanged()
    {
        DockLayoutState? snapshot = OnLayoutChanged is not null ? CaptureLayout() : null;
        if (snapshot is not null)
            OnLayoutChanged?.Invoke(snapshot);

        if (layoutChangedHandler is not null && layoutChangedHandler is not NullValue)
            InvokeScript(layoutChangedHandler);
    }

    private bool IsOwnedByRegisteredPane(UIComponent component)
    {
        for (int i = 0; i < panes.Count; i++)
        {
            if (ReferenceEquals(panes[i].Content, component))
                return true;
        }
        return false;
    }

    private bool TryAcceptExternalZone(DockPane pane, string zoneId)
    {
        if (!attachedZoneMap.TryGetValue(zoneId, out DockZoneHost? zone))
            return false;

        DetachContentFromCurrentParent(pane);
        return zone.AcceptPane(pane);
    }

    private void ReleaseFromExternalZone(DockPane pane, string zoneId)
    {
        if (attachedZoneMap.TryGetValue(zoneId, out DockZoneHost? zone))
            zone.ReleasePane(pane.Id);
    }

    private void DetachAllExternalPanes()
    {
        if (layout.ExternalZones.Count == 0)
            return;

        foreach (var (paneId, zoneId) in layout.ExternalZones.ToArray())
        {
            layout.ExternalZones.Remove(paneId);
            if (paneMap.TryGetValue(paneId, out DockPane? pane))
            {
                ReleaseFromExternalZone(pane, zoneId);
                ReattachContentToWorkspace(pane);
            }
        }
    }

    private void DetachContentFromCurrentParent(DockPane pane)
    {
        if (ReferenceEquals(pane.Content, centerContent))
            return;

        pane.Content.Parent?.Remove(pane.Content);
    }

    private void ReattachContentToWorkspace(DockPane pane)
    {
        if (ReferenceEquals(pane.Content, centerContent))
            return;

        if (pane.Content.Parent is { } existingParent && !ReferenceEquals(existingParent, this))
            existingParent.Remove(pane.Content);

        if (!ReferenceEquals(pane.Content.Parent, this))
            Add(pane.Content);
    }

    private static bool IsCenterEdgeTarget(string? targetPaneId) => targetPaneId is null;
}
