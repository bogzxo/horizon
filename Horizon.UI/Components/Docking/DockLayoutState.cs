namespace Horizon.UI.Components;

/// <summary>Complete serializable snapshot of a <see cref="DockWorkspace"/> tree, floating windows, visibility, and remembered placements.</summary>
public sealed class DockLayoutState
{
    public const int CURRENT_VERSION = 1;

    /// <summary>Schema version for forward/backward migration checks.</summary>
    public int Version { get; set; } = CURRENT_VERSION;

    /// <summary>Root node of the docked split/tab tree, or null when nothing is docked.</summary>
    public DockLayoutNode? Root { get; set; }

    /// <summary>Active floating panes in back-to-front Z-order (last entry is topmost).</summary>
    public List<DockFloatingState> Floating { get; set; } = [];

    /// <summary>Saved visibility flag per pane ID.</summary>
    public Dictionary<string, bool> Visibility { get; set; } = new(StringComparer.Ordinal);

    /// <summary>Maps pane IDs currently hosted in outer IDE/shell regions to their external zone ID.</summary>
    public Dictionary<string, string> ExternalZones { get; set; } = new(StringComparer.Ordinal);

    /// <summary>Saved placement per pane ID so hidden panes reopen at their exact previous dock spot or floating bounds.</summary>
    public Dictionary<string, DockSavedPlacement> RememberedPlacements { get; set; } = new(StringComparer.Ordinal);

    /// <summary>Creates an independent deep copy of this layout state.</summary>
    public DockLayoutState DeepClone()
    {
        var copy = new DockLayoutState
        {
            Version = Version,
            Root = Root?.DeepClone(),
            Floating = new List<DockFloatingState>(Floating.Count),
            Visibility = new Dictionary<string, bool>(Visibility, StringComparer.Ordinal),
            ExternalZones = new Dictionary<string, string>(ExternalZones, StringComparer.Ordinal),
            RememberedPlacements = new Dictionary<string, DockSavedPlacement>(RememberedPlacements.Count, StringComparer.Ordinal)
        };

        foreach (DockFloatingState item in Floating)
            copy.Floating.Add(item.DeepClone());

        foreach (var (paneId, placement) in RememberedPlacements)
            copy.RememberedPlacements[paneId] = placement.DeepClone();

        return copy;
    }
}

/// <summary>Base node inside a <see cref="DockLayoutState"/> split tree.</summary>
public abstract class DockLayoutNode
{
    /// <summary>Deep-clones this subtree node.</summary>
    public abstract DockLayoutNode DeepClone();
}

/// <summary>Binary split dividing space between <see cref="First"/> (Left/Top) and <see cref="Second"/> (Right/Bottom).</summary>
public sealed class DockSplitNode : DockLayoutNode
{
    public DockSplitOrientation Orientation { get; set; }

    public float Ratio { get; set; } = 0.5f;

    public DockLayoutNode First { get; set; } = null!;

    public DockLayoutNode Second { get; set; } = null!;

    public override DockLayoutNode DeepClone() => new DockSplitNode
    {
        Orientation = Orientation,
        Ratio = Ratio,
        First = First.DeepClone(),
        Second = Second.DeepClone()
    };
}

/// <summary>Leaf dock group holding zero (center slot) or more tabbed pane IDs.</summary>
public sealed class DockTabGroupNode : DockLayoutNode
{
    public List<string> PaneIds { get; set; } = [];

    public string? ActivePaneId { get; set; }

    public bool IsCenterSlot { get; set; }

    public override DockLayoutNode DeepClone() => new DockTabGroupNode
    {
        PaneIds = [.. PaneIds],
        ActivePaneId = ActivePaneId,
        IsCenterSlot = IsCenterSlot
    };
}

/// <summary>Saved workspace-relative rectangle for a floating <see cref="DockPane"/>.</summary>
public sealed class DockFloatingState
{
    public string PaneId { get; set; } = string.Empty;
    public float X { get; set; }
    public float Y { get; set; }
    public float Width { get; set; }
    public float Height { get; set; }

    public DockFloatingState DeepClone() => new()
    {
        PaneId = PaneId,
        X = X,
        Y = Y,
        Width = Width,
        Height = Height
    };
}

/// <summary>Remembered placement metadata used to restore a hidden pane to its exact prior dock spot or floating bounds.</summary>
public sealed class DockSavedPlacement
{
    public DockSide Side { get; set; } = DockSide.Left;
    public string? AnchorPaneId { get; set; }
    public List<string>? AnchorSubtreePaneIds { get; set; }
    public List<string>? TabGroupPaneIds { get; set; }
    public int TabIndex { get; set; } = -1;
    public bool AnchorTargetIsCenter { get; set; }
    public float Ratio { get; set; } = 0.22f;
    public DockFloatingState? FloatingBounds { get; set; }
    public string? ExternalZoneId { get; set; }

    public DockSavedPlacement DeepClone() => new()
    {
        Side = Side,
        AnchorPaneId = AnchorPaneId,
        AnchorSubtreePaneIds = AnchorSubtreePaneIds is null ? null : [.. AnchorSubtreePaneIds],
        TabGroupPaneIds = TabGroupPaneIds is null ? null : [.. TabGroupPaneIds],
        TabIndex = TabIndex,
        AnchorTargetIsCenter = AnchorTargetIsCenter,
        Ratio = Ratio,
        FloatingBounds = FloatingBounds?.DeepClone(),
        ExternalZoneId = ExternalZoneId
    };
}
