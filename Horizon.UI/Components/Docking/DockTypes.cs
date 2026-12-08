using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>Edge or presentation mode where a <see cref="DockPane"/> sits in a <see cref="DockWorkspace"/>.</summary>
public enum DockSide
{
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
    Center = 4,
    Float = 5
}

/// <summary>Axis along which a <see cref="DockSplitNode"/> divides its bounds into First and Second children.</summary>
public enum DockSplitOrientation
{
    /// <summary>Divides horizontally: First on the left, Second on the right.</summary>
    Horizontal = 0,

    /// <summary>Divides vertically: First on the top, Second on the bottom (Y-up UI coordinates).</summary>
    Vertical = 1
}

/// <summary>Visual chrome style for <see cref="DockWorkspace"/>, <see cref="DockPaneHost"/>, and <see cref="DockZoneHost"/>.</summary>
public enum DockChromeStyle
{
    /// <summary>
    /// Automatically adapts to the enclosing <see cref="Skinning.UISurfaceContext"/> and skin geometry:
    /// <see cref="Flat"/> on square skins, <see cref="Embedded"/> inside a card or translucent host, and <see cref="Carded"/> on a bare canvas.
    /// </summary>
    Auto = 0,

    /// <summary>Hairline-separated sections that inherit the enclosing card's surface with no redundant slab fill or outline.</summary>
    Embedded = 1,

    /// <summary>Independent rounded <see cref="Skinning.UISurfaceRole.Card"/> islands separated by card gutters.</summary>
    Carded = 2,

    /// <summary>Flush square sections separated by single hairlines (for square skins).</summary>
    Flat = 3
}

/// <summary>Resolved drop target zone while interactively dragging a docked tab/header or floating pane.</summary>
public enum DockDropZone
{
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
    Tab = 4,
    WorkspaceLeft = 5,
    WorkspaceRight = 6,
    WorkspaceTop = 7,
    WorkspaceBottom = 8,
    Float = 9,
    ExternalZone = 10
}

/// <summary>Resolved drop target including target pane/external zone ID, zone kind, and visual preview rectangle.</summary>
public readonly record struct DockDropTarget(
    string? TargetPaneId,
    DockDropZone Zone,
    UIRect PreviewRect,
    string? ExternalZoneId = null,
    string? ExternalLabel = null);

/// <summary>Optional compact icon action displayed in a <see cref="DockPane"/> title/tab bar.</summary>
public sealed class DockPaneAction
{
    public DockPaneAction()
    { }

    public DockPaneAction(
        string icon,
        Action onPressed,
        string tooltip = "",
        Func<bool>? isActive = null,
        UITone tone = UITone.Neutral,
        Func<bool>? isEnabled = null,
        Func<bool>? isVisible = null)
    {
        Icon = icon;
        OnPressed = onPressed;
        Tooltip = tooltip;
        IsActive = isActive;
        Tone = tone;
        IsEnabled = isEnabled;
        IsVisible = isVisible;
    }

    /// <summary>Codicon symbol name rendered from <see cref="Drawing.UISymbols"/>.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>Optional tooltip text shown on hover.</summary>
    public string Tooltip { get; set; } = string.Empty;

    /// <summary>Semantic colour tone applied to the icon and hover tint.</summary>
    public UITone Tone { get; set; } = UITone.Neutral;

    /// <summary>Optional callback returning whether this toggle action currently renders highlighted.</summary>
    public Func<bool>? IsActive { get; set; }

    /// <summary>Optional callback returning whether this action can be pressed (defaults to enabled).</summary>
    public Func<bool>? IsEnabled { get; set; }

    /// <summary>Optional callback returning whether this action is shown in the header (defaults to visible).</summary>
    public Func<bool>? IsVisible { get; set; }

    /// <summary>Action invoked when the title action button is clicked.</summary>
    public Action? OnPressed { get; set; }
}

/// <summary>
/// A named, dockable/floatable panel hosted by a <see cref="DockWorkspace"/> or <see cref="DockZoneHost"/>,
/// with persisted visibility and placement.
/// <para>
/// Header contract: the dock host renders <see cref="Icon"/>, <see cref="Title"/>, <see cref="Context"/>,
/// <see cref="Subtitle"/>, <see cref="LeadingActions"/>, and <see cref="TitleActions"/> plus float/close buttons
/// and inter-pane separators. Pane <see cref="Content"/> should render its body content only—never a duplicate
/// title row, outer frame, or fixed-side edge divider.
/// </para>
/// </summary>
public sealed class DockPane
{
    private string title = string.Empty;
    private string context = string.Empty;
    private string subtitle = string.Empty;
    private string icon = string.Empty;

    public DockPane()
    { }

    public DockPane(string id, string title, UIComponent content)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(id);
        ArgumentNullException.ThrowIfNull(content);

        Id = id;
        this.title = title;
        Content = content;
    }

    /// <summary>Stable unique identifier used for persistence across sessions and reloads.</summary>
    public string Id { get; init; } = string.Empty;

    /// <summary>Human-readable header/tab title.</summary>
    public string Title
    {
        get => title;
        set
        {
            string next = value ?? string.Empty;
            if (string.Equals(title, next, StringComparison.Ordinal))
                return;
            title = next;
            Invalidate();
        }
    }

    /// <summary>
    /// Optional muted secondary context shown beside <see cref="Title"/> in a single-pane header
    /// (for example the active scene name or selected entity name). Trimmed first when space is tight.
    /// </summary>
    public string Context
    {
        get => context;
        set
        {
            string next = value ?? string.Empty;
            if (string.Equals(context, next, StringComparison.Ordinal))
                return;
            context = next;
            Invalidate();
        }
    }

    /// <summary>
    /// Optional compact subtitle row shown directly beneath the header bar (for example a component's namespace
    /// or secondary status line). Empty omits the row cleanly.
    /// </summary>
    public string Subtitle
    {
        get => subtitle;
        set
        {
            string next = value ?? string.Empty;
            if (string.Equals(subtitle, next, StringComparison.Ordinal))
                return;
            subtitle = next;
            Invalidate();
        }
    }

    /// <summary>Optional Codicon symbol name shown before <see cref="Title"/>.</summary>
    public string Icon
    {
        get => icon;
        set
        {
            string next = value ?? string.Empty;
            if (string.Equals(icon, next, StringComparison.Ordinal))
                return;
            icon = next;
            Invalidate();
        }
    }

    /// <summary>Child component hosted inside this pane's body area.</summary>
    public UIComponent Content { get; set; } = null!;

    /// <summary>Whether the pane displays a close button that hides the pane (preserving its placement).</summary>
    public bool Closable { get; set; } = true;

    /// <summary>Whether the pane can detach into a floating window.</summary>
    public bool CanFloat { get; set; } = true;

    /// <summary>Whether the pane can dock into split or tab zones.</summary>
    public bool CanDock { get; set; } = true;

    /// <summary>
    /// When false (default), the dock host owns the body surface and edge separators so the pane integrates
    /// seamlessly into translucent or carded hosts. Set true only when <see cref="Content"/> renders its own opaque canvas.
    /// </summary>
    public bool OwnsBodySurface { get; set; }

    /// <summary>Minimum allowed size while docked or floating.</summary>
    public Vector2 MinSize { get; set; } = new(140.0f, 90.0f);

    /// <summary>Default dock side when no saved layout places this pane.</summary>
    public DockSide DefaultSide { get; set; } = DockSide.Left;

    /// <summary>Default split ratio used when first docking at <see cref="DefaultSide"/>.</summary>
    public float DefaultRatio { get; set; } = 0.22f;

    /// <summary>Initial size when floating without a remembered floating rectangle.</summary>
    public Vector2 DefaultFloatSize { get; set; } = new(340.0f, 260.0f);

    /// <summary>Initial visibility when no saved state exists.</summary>
    public bool DefaultVisible { get; set; } = true;

    /// <summary>Optional compact buttons shown on the left of the pane's header bar before the icon/title (e.g. Back).</summary>
    public IReadOnlyList<DockPaneAction>? LeadingActions { get; set; }

    /// <summary>Optional compact buttons shown on the right of the pane's header bar before float/close.</summary>
    public IReadOnlyList<DockPaneAction>? TitleActions { get; set; }

    /// <summary>Optional per-pane notification invoked whenever this pane's visibility changes.</summary>
    public Action<bool>? OnVisibilityChanged { get; set; }

    internal event Action? Changed;

    /// <summary>Notifies the hosting <see cref="DockWorkspace"/> or <see cref="DockZoneHost"/> to re-arrange and repaint header chrome.</summary>
    public void Invalidate() => Changed?.Invoke();
}
