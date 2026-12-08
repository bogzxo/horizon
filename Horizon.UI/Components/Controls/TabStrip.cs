using System.Numerics;

using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>One tab of a <see cref="TabStrip"/>, a document that is open.</summary>
public sealed class StripTab
{
    /// <summary>What it says, the name of the file.</summary>
    public string Title { get; set; } = string.Empty;

    /// <summary>One of the icons every skin has (<see cref="UISymbols"/>) in front of the title. Empty for none.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>The colour of the icon, null for the colour of the title.</summary>
    public Vector4? IconColor { get; set; }

    /// <summary>
    /// The colour of the title, null for the skin's (bright on the open one, dim on the rest). For saying something about
    /// the file at a glance, changed since the last commit say. The one that isn't open is drawn a little fainter, and
    /// the open one keeps the skin's text on its lit pill with a crisp dot beside its title in this colour.
    /// </summary>
    public Vector4? TitleColor { get; set; }

    /// <summary>What comes up when the pointer rests on it, the whole path of the file say.</summary>
    public string Tooltip { get; set; } = string.Empty;

    /// <summary>Whether it has changes that aren't saved, a dot where its x is until the pointer comes for the x.</summary>
    public bool Modified { get; set; }

    /// <summary>
    /// Whether it's pinned, kept open and at the front, VS Code's pinned tabs. A pin where its x is, which unpins it
    /// (<see cref="TabStrip.OnUnpin"/>), and the middle button doesn't close it. The program keeps the pinned ones first.
    /// </summary>
    public bool Pinned { get; set; }

    /// <summary>Colours of participants in this tab, drawn after its title.</summary>
    public IReadOnlyList<Vector4> PresenceColors
    {
        get => presenceColors;
        set
        {
            presenceColors = value;
            PresenceOverflow = value.Count > 3 ? $"+{value.Count - 3}" : string.Empty;
        }
    }

    private IReadOnlyList<Vector4> presenceColors = [];
    internal string PresenceOverflow { get; private set; } = string.Empty;

    /// <summary>Whatever the program wants to know the tab by.</summary>
    public object? Tag { get; set; }

    // The title cut short to the room it had last, kept until the title, room, font or scale changes
    internal string? fittedOf;
    internal float fittedRoom;
    internal UIFont? fittedFont;
    internal float fittedScale;
    internal string fitted = string.Empty;

    // Unclamped natural width cached by tab properties and font/scale so WidthOf skips repeated Font.Measure calls per tick.
    internal string? widthOfTitle;
    internal string? widthOfIcon;
    internal UIFont? widthOfFont;
    internal float widthOfScale;
    internal int widthOfPresenceCount;
    internal string? widthOfPresenceOverflow;
    internal float widthCached;

    // Horizontal visual slide offset and velocity (in layout units) for critically-damped neighbor reflow and drop settling.
    internal float slideOffset;
    internal float slideVelocity;
}

/// <summary>
/// The row of tabs over an editor, a tab a document, VS Code's. The one that is open is lit with a line of the accent
/// along its top, every tab has its icon and its title, an x to close it on the one that is open and the one under
/// the pointer, and a dot instead of the x while it has changes that aren't saved. The middle button closes one too.
/// More than fit scroll along with the wheel, and the one that is open is always brought into sight.
/// <code>
/// strip.Tabs.Add(new StripTab { Title = "menu.hor", Icon = "layout", Tag = document });
/// strip.OnSelected = index => Show(strip.Tabs[index].Tag);
/// strip.OnClose = index => Close(strip.Tabs[index].Tag);
/// strip.OnContextMenu = point => ShowMenuFor(strip.TabAt(point));
/// </code>
/// </summary>
public class TabStrip : UIComponent
{
    internal const float TAB_PADDING = 10.0f;
    private const float GAP = 6.0f;
    private const float GIT_DOT = 6.0f;
    private const float GIT_DOT_GAP = 5.0f;
    private const float WHEEL_STEP = 60.0f;
    private const float PRESENCE_DOT = 6.0f;
    private const float PRESENCE_STEP = PRESENCE_DOT + 2.0f;
    private const float DRAG_THRESHOLD = 4.0f;
    private const float TEAR_OFF_ENTER = 26.0f;
    private const float TEAR_OFF_CANCEL = 22.0f;
    private const float SPRING_OMEGA = 22.0f;
    private const int ACTIVE_PILL_PART = -1;

    private float scroll;
    private UISpring scrollSpring = new(0.0f);
    private bool scrollAnimating;
    private UISpring activePillX;
    private UISpring activePillW;
    private bool pillReady;
    private int revealedSelection = -1;
    private float revealedWidth;
    private int hoveredTab = -1;
    private int pressedTab = -1;
    private bool pressedClose;
    private float dragStartX;
    private float dragPointerX;
    private float dragGrabOffsetX;
    private bool draggingTab;
    private bool tornOff;
    private StripTab? releasedTab;
    private UIOverscroll overscroll;

    // The tab the middle button went down on, closed if it comes up on the same one, the way a browser's tabs go
    private int middleTab = -1;
    private bool middleWas;

    /// <summary>The tabs, in their order. Change it as documents open and close.</summary>
    public List<StripTab> Tabs { get; } = [];

    /// <summary>Which tab is open, -1 for none.</summary>
    public int Selected { get; set; } = -1;

    /// <summary>Called with the tab that was clicked, to open it.</summary>
    public Action<int>? OnSelected { get; set; }

    /// <summary>Called with the tab whose x was clicked, to close it (or ask first).</summary>
    public Action<int>? OnClose { get; set; }

    /// <summary>Called with a pinned tab whose pin was clicked, to unpin it.</summary>
    public Action<int>? OnUnpin { get; set; }

    /// <summary>
    /// A tab dragged to where another was, with where it was and where it is now, the strip's own list already moved.
    /// Tabs aren't dragged unless this is set.
    /// </summary>
    public Action<int, int>? OnMoved { get; set; }

    /// <summary>Called while a dragged tab is pulled outside the strip vertically, with its index and pointer position.</summary>
    public Action<int, Vector2>? OnTearOffMove { get; set; }

    /// <summary>Called when a torn-off tab is released outside the strip, with its index and pointer position.</summary>
    public Action<int, Vector2>? OnTearOffDrop { get; set; }

    /// <summary>Called when a torn-off tab returns inside the strip or its drag is cancelled.</summary>
    public Action? OnTearOffCancel { get; set; }

    /// <summary>Current horizontal overscroll stretch in layout units, exposed for tests.</summary>
    internal float OverscrollStretch => overscroll.Stretch;

    /// <summary>Current content-space X of the sliding active tab pill, exposed for tests.</summary>
    internal float ActivePillX => activePillX.Value;

    /// <summary>Current width of the sliding active tab pill, exposed for tests.</summary>
    internal float ActivePillWidth => activePillW.Value;

    /// <summary>Whether the sliding active tab pill is still moving toward its target.</summary>
    internal bool IsActivePillMoving => !activePillX.IsSettled || !activePillW.IsSettled;

    /// <summary>Current horizontal scroll offset in layout units, exposed for tests.</summary>
    internal float ScrollOffset => scroll;

    /// <summary>Moves a tab, the selected one going along with it, and says so (<see cref="OnMoved"/>).</summary>
    public void Move(int from, int to)
    {
        if (from < 0 || from >= Tabs.Count || to < 0 || to >= Tabs.Count || from == to)
            return;

        UISkin? skin = Module?.Compositor.Skin;
        float speed = MotionSpeed;
        bool animate = skin is not null && speed > 0.0f;
        float movingWidth = 0.0f;
        float shiftedWidth = 0.0f;
        if (animate)
        {
            movingWidth = WidthOf(skin!, from);
            if (!draggingTab)
            {
                if (from < to)
                {
                    for (int i = from + 1; i <= to; i++)
                        shiftedWidth += WidthOf(skin!, i);
                }
                else
                {
                    for (int i = to; i < from; i++)
                        shiftedWidth += WidthOf(skin!, i);
                }
            }
        }

        StripTab moving = Tabs[from];
        Tabs.RemoveAt(from);
        Tabs.Insert(to, moving);
        if (Selected == from)
            Selected = to;
        else if (Selected > from && Selected <= to)
            Selected--;
        else if (Selected < from && Selected >= to)
            Selected++;

        if (animate)
        {
            if (from < to)
            {
                for (int i = from; i < to; i++)
                    Tabs[i].slideOffset += movingWidth;
                if (!draggingTab)
                    moving.slideOffset -= shiftedWidth;
            }
            else
            {
                for (int i = to + 1; i <= from; i++)
                    Tabs[i].slideOffset -= movingWidth;
                if (!draggingTab)
                    moving.slideOffset += shiftedWidth;
            }

            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
        }
        else
        {
            moving.slideOffset = 0.0f;
            moving.slideVelocity = 0.0f;
        }

        OnMoved?.Invoke(from, to);
    }

    private bool dragged;

    /// <summary>The scale of the text, or zero for a little smaller than the skin's.</summary>
    public float TextScale { get; set; }

    protected override bool HitTestVisible => true;

    private float ScaleOf(UISkin skin) => TextScale > 0.0f ? TextScale : skin.TextScale;

    private float Line(UISkin skin) => skin.Font.LineHeight * ScaleOf(skin);

    protected override Vector2 Measure(UISkin skin) => new(0.0f, MathF.Round(Line(skin) + TAB_PADDING * 1.6f));

    /// <summary>
    /// The most a tab is wide, its title cut short in the middle with dots past that so the start and the end of it (the
    /// extension) still show. 0 for as wide as its title. One long name took most of the strip and pushed the rest off it.
    /// </summary>
    public float MaxTabWidth { get; set; }

    /// <summary>Omit partially visible inactive tabs, including their pointer targets, at the strip edges.</summary>
    public bool HideClippedTabs { get; set; }

    /// <summary>Whether active and hovered tab pills emit a concentric crystal rim suited to translucent glass bars.</summary>
    public bool Glassy { get; set; }

    /// <summary>Whether tabs show close buttons when active or hovered. Set false for fixed tool/stage tab strips.</summary>
    public bool Closable { get; set; } = true;

    /// <summary>Whether the active tab pill draws a 2pt bottom accent indicator.</summary>
    public bool ShowAccentBar { get; set; } = true;

    private bool HiddenAtEdge(int index, UIRect area) => HideClippedTabs && index != Selected
        && (area.Min.X < Bounds.Min.X - 0.5f || area.Max.X > Bounds.Max.X + 0.5f);

    // Inactive, unhovered, unmodified, unpinned tabs collapse the trailing close slot down to symmetric TAB_PADDING.
    private bool HasTrailingSlot(int index) =>
        ReservesTrailingSlot(index) || (Closable && index >= 0 && index < Tabs.Count && IsHovered && !draggingTab && index == hoveredTab);

    // The tabs whose width keeps room for the trailing slot. Hovering doesn't widen a tab: its x is drawn over the end of
    // the title instead, so the tabs after it don't shift along while the pointer passes over the strip
    private bool ReservesTrailingSlot(int index)
    {
        if (index < 0 || index >= Tabs.Count)
            return false;

        StripTab tab = Tabs[index];
        return (Closable && index == Selected) || tab.Modified || tab.Pinned;
    }

    private float WidthOf(UISkin skin, int index)
    {
        StripTab tab = Tabs[index];
        float scale = ScaleOf(skin);
        float line = skin.Font.LineHeight * scale;
        float baseWidth = CachedBaseWidth(skin, tab, scale);
        float trailing = ReservesTrailingSlot(index) ? GAP + line : 0.0f;
        float gitDot = index == Selected && tab.TitleColor is not null ? GIT_DOT + GIT_DOT_GAP : 0.0f;
        float raw = MathF.Ceiling(baseWidth + trailing + gitDot);
        float width = MaxTabWidth > 0.0f ? MathF.Min(raw, MaxTabWidth) : raw;
        return HideClippedTabs && Bounds.Width > 0 ? MathF.Min(width, Bounds.Width) : width;
    }

    private static float CachedBaseWidth(UISkin skin, StripTab tab, float scale)
    {
        IReadOnlyList<Vector4> presence = tab.PresenceColors;
        if (ReferenceEquals(tab.widthOfTitle, tab.Title)
            && ReferenceEquals(tab.widthOfIcon, tab.Icon)
            && ReferenceEquals(tab.widthOfFont, skin.Font)
            && tab.widthOfScale == scale
            && tab.widthOfPresenceCount == presence.Count
            && ReferenceEquals(tab.widthOfPresenceOverflow, tab.PresenceOverflow))
            return tab.widthCached;

        float line = skin.Font.LineHeight * scale;
        float icon = tab.Icon.Length > 0 ? line + GAP : 0.0f;
        float raw = TAB_PADDING * 2.0f + icon + skin.Font.Measure(tab.Title, scale, markup: false).X
            + PresenceWidth(tab, skin, scale);

        tab.widthOfTitle = tab.Title;
        tab.widthOfIcon = tab.Icon;
        tab.widthOfFont = skin.Font;
        tab.widthOfScale = scale;
        tab.widthOfPresenceCount = presence.Count;
        tab.widthOfPresenceOverflow = tab.PresenceOverflow;
        tab.widthCached = raw;
        return raw;
    }

    private static float PresenceWidth(StripTab tab, UISkin skin, float scale)
    {
        int count = tab.PresenceColors.Count;
        return count == 0 ? 0 : 4 + Math.Min(3, count) * PRESENCE_STEP +
            (count > 3 ? skin.Font.Measure(tab.PresenceOverflow, scale * 0.8f, markup: false).X : 0);
    }

    // The dots a title cut short has in its middle
    private const string CUT = "...";

    /// <summary>Helper method for a tab's title in so much room, cut in the middle with dots, kept on the tab until title, room, font or scale changes.</summary>
    private static string Fitted(StripTab tab, UISkin skin, float scale, float room)
    {
        if (ReferenceEquals(tab.fittedOf, tab.Title) && tab.fittedRoom == room
            && ReferenceEquals(tab.fittedFont, skin.Font) && tab.fittedScale == scale)
            return tab.fitted;

        string title = tab.Title, shown = title;
        if (skin.Font.Measure(title, scale, markup: false).X > room + 0.5f)
        {
            // As many characters of the end as of the start, a few more of the start when it's odd, the most that fit
            float dots = skin.Font.Measure(CUT, scale, markup: false).X;
            int low = 0, high = title.Length;
            while (low < high)
            {
                int keep = (low + high + 1) / 2;
                int head = (keep + 1) / 2, tail = keep - head;
                float wide = skin.Font.Measure(title.AsSpan(0, head), scale, markup: false).X + dots + skin.Font.Measure(title.AsSpan(title.Length - tail), scale, markup: false).X;
                if (wide <= room)
                    low = keep;
                else
                    high = keep - 1;
            }

            int start = (low + 1) / 2, end = low - start;
            shown = title[..start] + CUT + title[(title.Length - end)..];
        }

        (tab.fittedOf, tab.fittedRoom, tab.fittedFont, tab.fittedScale, tab.fitted) = (title, room, skin.Font, scale, shown);
        return shown;
    }

    private UIRect SlotBounds(UISkin skin, int index)
    {
        float x = Bounds.Min.X - scroll;
        for (int i = 0; i < index; i++)
            x += WidthOf(skin, i);

        return new UIRect(new Vector2(x, Bounds.Min.Y), new Vector2(x + WidthOf(skin, index), Bounds.Max.Y));
    }

    private float TotalTabsWidth(UISkin skin)
    {
        float total = 0.0f;
        for (int i = 0; i < Tabs.Count; i++)
            total += WidthOf(skin, i);
        return total;
    }

    private float DragLeftFor(UISkin skin, int tabIndex, float pointerX)
    {
        float width = WidthOf(skin, tabIndex);
        float maxLeft = MathF.Max(Bounds.Min.X, Bounds.Max.X - width);
        return Math.Clamp(pointerX - dragGrabOffsetX, Bounds.Min.X, maxLeft);
    }

    private int FindDropSlot(UISkin skin, int current, float dragCenter)
    {
        float x = Bounds.Min.X - scroll - overscroll.Stretch;
        int target = current;

        // Advance right while the dragged center has crossed subsequent neighbor slot midpoints.
        float cursor = x;
        for (int i = 0; i < Tabs.Count; i++)
        {
            float w = WidthOf(skin, i);
            if (i > current)
            {
                if (dragCenter > cursor + w * 0.5f)
                    target = i;
                else
                    break;
            }
            cursor += w;
        }

        if (target != current)
            return target;

        // Otherwise retreat left if the dragged center has crossed preceding neighbor slot midpoints.
        cursor = x;
        for (int i = 0; i < current; i++)
            cursor += WidthOf(skin, i);

        for (int i = current - 1; i >= 0; i--)
        {
            float w = WidthOf(skin, i);
            cursor -= w;
            if (dragCenter < cursor + w * 0.5f)
                target = i;
            else
                break;
        }

        return target;
    }

    /// <summary>Where a tab is, in the module's units, scrolled along. Partly or wholly out of sight past the ends of a strip that is too short.</summary>
    public UIRect TabBounds(int index)
    {
        if (Module?.Compositor.Skin is not { } skin || index < 0 || index >= Tabs.Count)
            return default;

        float x = Bounds.Min.X - scroll - overscroll.Stretch;
        for (int i = 0; i < index; i++)
            x += WidthOf(skin, i);

        return new UIRect(new Vector2(x, Bounds.Min.Y), new Vector2(x + WidthOf(skin, index), Bounds.Max.Y));
    }

    /// <summary>Where the x that closes a tab is.</summary>
    public UIRect CloseBounds(int index)
    {
        UIRect tab = TabBounds(index);
        if (tab.IsEmpty || Module?.Compositor.Skin is not { } skin)
            return default;

        float side = MathF.Round(Line(skin));
        float right = Math.Clamp(
            HasTrailingSlot(index) ? tab.Max.X - TAB_PADDING + side * 0.25f : tab.Max.X - TAB_PADDING,
            tab.Min.X,
            tab.Max.X);
        float left = MathF.Max(tab.Min.X, right - side);
        float top = MathF.Max(tab.Min.Y, tab.Center.Y - side * 0.5f);
        float bottom = MathF.Min(tab.Max.Y, tab.Center.Y + side * 0.5f);
        return new UIRect(new Vector2(left, top), new Vector2(right, bottom));
    }

    /// <summary>Which tab is at a point, in the module's units, -1 for none. For a context menu.</summary>
    public int TabAt(Vector2 point)
    {
        if (!Bounds.Contains(point))
            return -1;

        for (int i = 0; i < Tabs.Count; i++)
        {
            UIRect area = TabBounds(i);
            if (!HiddenAtEdge(i, area) && area.Contains(point))
                return i;
        }

        return -1;
    }

    private Vector2 Pointer => Module is { } module ? module.ToLocal(module.Compositor.Pointer.Position) : default;

    protected override void Update(float dt)
    {
        int over = IsHovered ? TabAt(Pointer) : -1;
        hoveredTab = !draggingTab ? over : -1;
        Tooltip = over >= 0 ? Tabs[over].Tooltip : string.Empty;

        var mouse = Horizon.Engine.GameEngine.Instance?.Input.Mouse;
        bool middle = mouse is not null && mouse.IsDown(Horizon.Input.MouseButton.Middle);
        if (middle && !middleWas)
            middleTab = over;
        else if (!middle && middleWas && middleTab >= 0 && middleTab == over && middleTab < Tabs.Count && !Tabs[middleTab].Pinned)
            OnClose?.Invoke(middleTab);
        if (!middle)
            middleTab = -1;
        middleWas = middle;

        // Critically-damped analytical spring for tab slide offsets (0 work when idle).
        float speed = MotionSpeed;
        float springDt = dt > 0.0f ? MathF.Min(dt, 1.0f / 30.0f) : 0.0f;
        bool sliding = false;
        for (int i = 0; i < Tabs.Count; i++)
        {
            StripTab tab = Tabs[i];
            if (tab.slideOffset == 0.0f && tab.slideVelocity == 0.0f)
                continue;

            if (speed <= 0.0f)
            {
                tab.slideOffset = 0.0f;
                tab.slideVelocity = 0.0f;
                continue;
            }

            if (springDt > 0.0f)
            {
                float omega = SPRING_OMEGA * speed;
                float exp = MathF.Exp(-omega * springDt);
                float c = tab.slideVelocity + omega * tab.slideOffset;
                tab.slideOffset = exp * (tab.slideOffset + c * springDt);
                tab.slideVelocity = exp * (tab.slideVelocity - omega * c * springDt);
            }

            if (MathF.Abs(tab.slideOffset) < 0.05f && MathF.Abs(tab.slideVelocity) < 0.5f)
            {
                tab.slideOffset = 0.0f;
                tab.slideVelocity = 0.0f;
            }
            else
            {
                sliding = true;
            }
        }

        if (releasedTab is not null && releasedTab.slideOffset == 0.0f && releasedTab.slideVelocity == 0.0f)
            releasedTab = null;

        float scrollDt = ScrollMotionDelta(dt);
        if (overscroll.Active)
            overscroll.Step(scrollDt, speed);

        // The one that is open is brought into sight, whichever way it is off. One wider than the strip is shown from its
        // start, it was shown its end one tick and its start the next and the title shook like a shitting dog
        if (Selected >= 0 && Selected < Tabs.Count && !IsPressed && !draggingTab
            && Module?.Compositor.Skin is { } skin
            && (!HideClippedTabs || revealedSelection != Selected || revealedWidth != Bounds.Width))
        {
            float tabStart = 0.0f;
            for (int i = 0; i < Selected; i++)
                tabStart += WidthOf(skin, i);
            float tabWidth = WidthOf(skin, Selected);
            float baseScroll = scrollAnimating ? scrollSpring.Target : scroll;
            float wantedScroll = baseScroll;
            if (tabStart < baseScroll || tabWidth > Bounds.Width)
                wantedScroll = tabStart;
            else if (tabStart + tabWidth > baseScroll + Bounds.Width)
                wantedScroll = tabStart + tabWidth - Bounds.Width;

            float maxScroll = MathF.Max(0.0f, TotalTabsWidth(skin) - Bounds.Width);
            wantedScroll = Math.Clamp(wantedScroll, 0.0f, maxScroll);

            if (wantedScroll != baseScroll)
            {
                overscroll.Stop();
                if (HideClippedTabs || !UIDrawList.Motion || speed <= 0.0f || MathF.Abs(wantedScroll - scroll) > MathF.Max(Bounds.Width, 1.0f) * 2.0f)
                {
                    scroll = wantedScroll;
                    scrollSpring.Snap(scroll);
                    scrollAnimating = false;
                }
                else
                {
                    if (!scrollAnimating)
                        scrollSpring.Snap(scroll);
                    scrollSpring.SetTarget(wantedScroll);
                    scrollAnimating = true;
                }
            }
        }

        if (scrollAnimating)
        {
            if (HideClippedTabs || !UIDrawList.Motion || speed <= 0.0f)
            {
                scroll = scrollSpring.Target;
                scrollSpring.Snap(scroll);
                scrollAnimating = false;
            }
            else
            {
                scrollAnimating = scrollSpring.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.1f);
                scroll = scrollSpring.Value;
            }
        }

        revealedSelection = Selected;
        revealedWidth = Bounds.Width;
        ClampScroll();

        // Matched-geometry sliding selection pill in content space so scrolling moves the pill rigidly with tabs.
        bool pillMoving = false;
        if (Selected >= 0 && Selected < Tabs.Count && Module?.Compositor.Skin is { } pillSkin)
        {
            float targetX = 0.0f;
            for (int i = 0; i < Selected; i++)
                targetX += WidthOf(pillSkin, i);
            float targetW = WidthOf(pillSkin, Selected);

            if (draggingTab && !tornOff && pressedTab == Selected)
            {
                float dragLeft = DragLeftFor(pillSkin, Selected, dragPointerX);
                float baseX = Bounds.Min.X - scroll - overscroll.Stretch;
                activePillX.Snap(dragLeft - baseX);
                activePillW.Snap(targetW);
                pillReady = true;
            }
            else
            {
                targetX += Tabs[Selected].slideOffset;
                if (!pillReady || !UIDrawList.Motion || speed <= 0.0f)
                {
                    activePillX.Snap(targetX);
                    activePillW.Snap(targetW);
                    pillReady = true;
                }
                else
                {
                    activePillX.SetTarget(targetX);
                    activePillW.SetTarget(targetW);
                    bool movingX = activePillX.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.1f);
                    bool movingW = activePillW.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.1f);
                    pillMoving = movingX || movingW;
                }
            }
        }
        else
        {
            pillReady = false;
            activePillX.Snap(activePillX.Value);
            activePillW.Snap(activePillW.Value);
        }

        if (sliding || overscroll.Active || scrollAnimating || pillMoving)
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
    }

    private void ClampScroll()
    {
        if (Module?.Compositor.Skin is not { } skin)
            return;

        float total = TotalTabsWidth(skin);
        TabsWidth = total;
        float maxScroll = MathF.Max(0.0f, total - Bounds.Width);
        scroll = Math.Clamp(scroll, 0.0f, maxScroll);
        if (HideClippedTabs)
        {
            overscroll.Stop();
            scrollAnimating = false;

            // Start with a whole tab at the left edge, rather than reserving a blank fragment
            // for the preceding tab. A short final page is preferable to a broken filename.
            float start = 0;
            for (int i = 0; i < Tabs.Count - 1 && start < scroll - 0.5f; i++)
                start += WidthOf(skin, i);
            scroll = start;
            scrollSpring.Snap(scroll);
        }
        else if (!scrollAnimating)
        {
            scrollSpring.Snap(scroll);
        }
        else if (scrollSpring.Target > maxScroll)
        {
            scrollSpring.SetTarget(maxScroll);
        }
    }

    /// <summary>How wide the tabs are all together, as of the last tick, more than the strip is wide when they don't all fit.</summary>
    public float TabsWidth { get; private set; }

    /// <summary>What the open tab's pill is filled with, the text's colour faintly, the one pick there is in lists and menus.</summary>
    public static Vector4 OpenFill(UISkin skin) => skin.TextColor with { W = ListBox.PICKED };

    /// <summary>
    /// The colour a tab's title is written in: the skin's text on the open one whatever the tab's own colour (that's a
    /// line under it), the tab's own colour a little fainter on the rest, or the skin's dim text without one.
    /// </summary>
    public Vector4 TitleColorOf(int index, UISkin skin)
    {
        if (index == Selected)
            return skin.TextColor;

        return index >= 0 && index < Tabs.Count && Tabs[index].TitleColor is { } own ? own with { W = own.W * 0.75f } : skin.DimTextColor;
    }

    protected override long PaintVersion
    {
        get
        {
            if (scrollAnimating || !activePillX.IsSettled || !activePillW.IsSettled)
                return -1;

            var hash = new HashCode();
            hash.Add(TextScale);
            hash.Add(MaxTabWidth);
            hash.Add(HideClippedTabs);
            hash.Add(Glassy);
            hash.Add(Selected);
            hash.Add(scroll);
            hash.Add(overscroll.Stretch);
            hash.Add(draggingTab);
            hash.Add(tornOff);
            hash.Add(draggingTab ? pressedTab : -1);
            hash.Add(draggingTab ? dragPointerX : 0.0f);
            hash.Add(draggingTab ? dragGrabOffsetX : 0.0f);
            hash.Add(Tabs.Count);

            for (int i = 0; i < Tabs.Count; i++)
            {
                StripTab tab = Tabs[i];
                hash.Add(tab.Title);
                hash.Add(tab.Icon);
                hash.Add(tab.IconColor);
                hash.Add(tab.TitleColor);
                hash.Add(tab.Modified);
                hash.Add(tab.Pinned);
                hash.Add(tab.slideOffset);
                hash.Add(ReferenceEquals(tab, releasedTab));
                IReadOnlyList<Vector4> presence = tab.PresenceColors;
                hash.Add(presence.Count);
                for (int j = 0; j < presence.Count; j++)
                    hash.Add(presence[j]);
            }

            // Tab and close-button hover highlights depend on which tab (and close icon) the pointer is over,
            // not the raw pixel coordinate.
            int pointerTab = -1;
            bool hoveredClose = false;
            if (IsHovered && Module is not null)
            {
                Vector2 pointer = Pointer;
                pointerTab = TabAt(pointer);
                hoveredClose = pointerTab >= 0 && HasTrailingSlot(pointerTab) && CloseBounds(pointerTab).Contains(pointer);
            }
            hash.Add(IsHovered && !draggingTab ? hoveredTab : -1);
            hash.Add(pointerTab);
            hash.Add(hoveredClose);

            return hash.ToHashCode() & 0x7FFFFFFF;
        }
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        float scale = ScaleOf(skin);
        float line = Line(skin);
        Vector2 pointer = Pointer;
        Vector4 dim = skin.DimTextColor;
        hoveredTab = IsHovered && !draggingTab ? TabAt(pointer) : -1;

        int floatingIndex = -1;
        if (draggingTab && !tornOff && pressedTab >= 0 && pressedTab < Tabs.Count)
        {
            floatingIndex = pressedTab;
        }
        else if (releasedTab is not null && releasedTab.slideOffset != 0.0f)
        {
            for (int i = 0; i < Tabs.Count; i++)
            {
                if (ReferenceEquals(Tabs[i], releasedTab))
                {
                    floatingIndex = i;
                    break;
                }
            }
        }

        list.PushClip(Bounds);

        // Accumulate tab X incrementally in O(N) instead of calling TabBounds(i) per tab (which was O(N^2)).
        float baseX = Bounds.Min.X - scroll - overscroll.Stretch;
        float tabX = baseX;
        float side = MathF.Round(line);
        float floatingSlotX = 0.0f;
        float floatingWidth = 0.0f;

        // Shared matched-geometry sliding selection pill emitted in a dedicated part in both plain and glassy modes
        // with invariant quad count regardless of Selected (transparent when no valid tab is selected or while dragging it).
        bool hasSelected = Selected >= 0 && Selected < Tabs.Count;
        if (hasSelected)
        {
            if (draggingTab && !tornOff && pressedTab == Selected)
            {
                activePillX.Snap(DragLeftFor(skin, Selected, dragPointerX) - baseX);
                activePillW.Snap(WidthOf(skin, Selected));
                pillReady = true;
            }
            else if (!pillReady || !list.Moves || MotionSpeed <= 0.0f)
            {
                float selX = 0.0f;
                for (int i = 0; i < Selected; i++)
                    selX += WidthOf(skin, i);
                selX += Tabs[Selected].slideOffset;
                activePillX.Snap(selX);
                activePillW.Snap(WidthOf(skin, Selected));
                pillReady = true;
            }
        }
        else
        {
            pillReady = false;
        }

        list.BeginPart(ACTIVE_PILL_PART);
        bool showPill = hasSelected && !(draggingTab && pressedTab == Selected);
        float pillLeft = baseX + activePillX.Value;
        UIRect activeArea = new(new Vector2(pillLeft, Bounds.Min.Y), new Vector2(pillLeft + activePillW.Value, Bounds.Max.Y));
        UIRect activePill = activeArea.Shrink(new UIEdges(2.0f, 3.0f));
        if (!skin.HasSurface("tab"))
        {
            list.Box(activePill, showPill ? OpenFill(skin) : Vector4.Zero);
            if (ShowAccentBar)
            {
                // Place the 2pt accent bar cleanly inside the active pill, inset past its rounded corners.
                float accentInset = MathF.Max(skin.CornerRadius, 4.0f);
                float barMinX = activePill.Min.X + accentInset;
                float barMaxX = MathF.Max(barMinX, activePill.Max.X - accentInset);
                list.Rect(
                    new UIRect(new Vector2(barMinX, activePill.Min.Y), new Vector2(barMaxX, activePill.Min.Y + 2.0f)),
                    skin.AccentColor with { W = showPill ? 1.0f : 0.0f });
            }
        }

        for (int i = 0; i < Tabs.Count; i++)
        {
            StripTab tab = Tabs[i];
            float tabWidth = WidthOf(skin, i);
            float slotX = tabX;
            tabX += tabWidth;

            if (i == floatingIndex)
            {
                floatingSlotX = slotX;
                floatingWidth = tabWidth;
                continue;
            }

            list.BeginPart(i);
            float drawX = slotX + tab.slideOffset;
            UIRect area = new(new Vector2(drawX, Bounds.Min.Y), new Vector2(drawX + tabWidth, Bounds.Max.Y));
            if (HiddenAtEdge(i, area))
                continue;

            PaintTab(list, skin, i, tab, area, scale, line, side, pointer, dim, elevated: false, ghost: tornOff && i == pressedTab);
        }

        if (floatingIndex >= 0)
        {
            StripTab tab = Tabs[floatingIndex];
            list.BeginPart(floatingIndex);
            bool activeDrag = draggingTab && !tornOff;
            float drawX = activeDrag
                ? DragLeftFor(skin, floatingIndex, dragPointerX)
                : floatingSlotX + tab.slideOffset;
            UIRect area = new(new Vector2(drawX, Bounds.Min.Y), new Vector2(drawX + floatingWidth, Bounds.Max.Y));
            PaintTab(list, skin, floatingIndex, tab, area, scale, line, side, pointer, dim, elevated: activeDrag, ghost: false);
        }

        list.EndParts();
        list.PopClip();
    }

    private void PaintTab(
        UIDrawList list, UISkin skin, int index, StripTab tab, UIRect area,
        float scale, float line, float side, Vector2 pointer, Vector4 dim, bool elevated, bool ghost)
    {
        bool open = index == Selected;
        bool over = !draggingTab && IsHovered && area.Contains(pointer);
        UIRect pill = area.Shrink(new UIEdges(2.0f, 3.0f));

        // A pill under the open one, the one pick there is in lists and menus, and a fainter one under the pointer. It
        // was a square of the panel with a stripe of the accent along its top, sharp corners in a window of round ones.
        // Always painted, see-through when not lit, so the quads after it don't shift
        var tabState = open ? UISurfaceState.Selected : over ? UISurfaceState.Hover : UISurfaceState.Normal;
        bool styled = list.Surface("tab", tabState, area.Shrink(new UIEdges(1.0f, 2.0f, 1.0f, 0.0f)),
            ghost ? new Vector4(1, 1, 1, 0.4f) : null);
        if (styled && open && !ghost)
        {
            // The active tab's white face joins the editor below it.
            UIRect join = new(new Vector2(area.Min.X + 2.0f, area.Min.Y), new Vector2(area.Max.X - 2.0f, area.Min.Y + 1.0f));
            list.Rect(join, skin.FieldColor);
        }
        else if (!styled && elevated)
        {
            UISurfaceRecipe raised = skin.Tokens.ResolveSurface(UISurfaceRole.Raised);
            list.Box(pill, raised.Fill);
            list.Box(pill, OpenFill(skin));
            list.RoundOutline(pill, skin.Tokens.Metrics.RadiusMd, skin.Tokens.Metrics.BorderWidth, skin.BorderColor with { W = MathF.Max(skin.BorderColor.W, 0.45f) });
            if (open)
            {
                float accentInset = MathF.Max(skin.Tokens.Metrics.RadiusMd, 4.0f);
                float barMinX = pill.Min.X + accentInset;
                float barMaxX = MathF.Max(barMinX, pill.Max.X - accentInset);
                list.Rect(new UIRect(new Vector2(barMinX, pill.Min.Y), new Vector2(barMaxX, pill.Min.Y + 2.0f)), skin.AccentColor);
            }
        }
        else if (!styled && ghost)
        {
            list.Box(pill, skin.HoverColor with { W = skin.HoverColor.W * 0.4f });
            list.RoundOutline(pill, skin.Tokens.Metrics.RadiusMd, skin.Tokens.Metrics.BorderWidth, skin.BorderColor with { W = skin.BorderColor.W * 0.45f });
        }
        else if (!styled)
        {
            // Hover pill only; the open tab fill and accent bar glide via the shared ACTIVE_PILL_PART behind the tabs.
            list.Box(pill, !open && over ? skin.HoverColor : skin.HoverColor with { W = 0.0f });
            if (Glassy && !skin.Tokens.IsSquare)
            {
                Vector4 rim = open
                    ? skin.Tokens.PopupGlassEdge
                    : over
                        ? skin.Tokens.GlassEdge with { W = skin.Tokens.GlassEdge.W * 0.72f }
                        : Vector4.Zero;
                list.RoundOutline(pill, skin.Tokens.Metrics.RadiusMd, skin.Tokens.Metrics.BorderWidth, rim);
            }
        }

        // The title in its own colour (git's, say) on the tabs that aren't lit, the dot and the x in the strip's, so a
        // file that's new to git and one with changes not saved can still be told apart. The open one's title keeps the
        // skin's text for contrast on its lit pill, with a crisp 6pt git status dot beside it instead of a bottom bar
        float alphaScale = ghost ? 0.45f : 1.0f;
        Vector4 plain = (open ? skin.TextColor : dim) * new Vector4(1.0f, 1.0f, 1.0f, alphaScale);
        Vector4 text = TitleColorOf(index, skin) * new Vector4(1.0f, 1.0f, 1.0f, alphaScale);
        float x = area.Min.X + TAB_PADDING;

        if (tab.Icon.Length > 0)
        {
            Vector4 iconColor = (tab.IconColor ?? TitleColorOf(index, skin)) * new Vector4(1.0f, 1.0f, 1.0f, alphaScale);
            list.Symbol(tab.Icon, new UIRect(new Vector2(x, area.Center.Y - side * 0.5f), new Vector2(x + side, area.Center.Y + side * 0.5f)), iconColor);
            x += side + GAP;
        }

        // Up to the trailing close/pin/dirty slot when shown, or symmetric TAB_PADDING on resting inactive tabs
        bool reserved = (Closable && open) || tab.Pinned || tab.Modified;
        bool showTrailing = reserved || (Closable && over);
        float closeRight = area.Max.X - TAB_PADDING + side * 0.25f;
        UIRect close = showTrailing && !area.IsEmpty
            ? new UIRect(new Vector2(closeRight - side, area.Center.Y - side * 0.5f), new Vector2(closeRight, area.Center.Y + side * 0.5f))
            : default;
        // The title is fitted to the room the tab keeps, so it doesn't change as the pointer passes. A hovered tab with no
        // room kept for its x has the x over the end of its title, the title clipped short of it
        float trailingEdge = reserved ? close.Min.X - GAP : area.Max.X - TAB_PADDING;
        bool overlaid = showTrailing && !reserved;
        Vector4 gitMark = open && !ghost && tab.TitleColor is { } marked ? marked : Vector4.Zero;
        float gitDotRoom = gitMark.W > 0.0f ? GIT_DOT + GIT_DOT_GAP : 0.0f;
        float titleRoom = MathF.Max(0.0f, trailingEdge - x - gitDotRoom - PresenceWidth(tab, skin, scale));
        string title = Fitted(tab, skin, scale, titleRoom);
        // Always clipped, to the whole tab when nothing is over the title, so what's painted keeps the same shape
        float titleClip = overlaid ? MathF.Max(area.Min.X, close.Min.X - GAP * 0.5f) : area.Max.X;
        list.PushClip(new UIRect(area.Min, new Vector2(titleClip, area.Max.Y)));
        list.Text(title, new UIRect(new Vector2(x, area.Min.Y), new Vector2(area.Max.X, area.Max.Y)), Origin.Left, scale, text, markup: false);
        list.PopClip();

        // The open tab's own status colour (e.g. git modified) as a 6pt dot beside its title, never colliding with the
        // bottom accent bar. Always painted, transparent when unused, so the quad count stays invariant per tab.
        float titleWidth = tab.PresenceColors.Count > 0 || gitMark.W > 0.0f
            ? MathF.Min(skin.Font.Measure(title, scale, markup: false).X, titleRoom) : 0.0f;
        float gitRadius = GIT_DOT * 0.5f;
        float gitX = x + titleWidth + GIT_DOT_GAP;
        list.RoundRect(
            new UIRect(new Vector2(gitX, area.Center.Y - gitRadius), new Vector2(gitX + GIT_DOT, area.Center.Y + gitRadius)),
            gitRadius,
            gitMark);

        int dots = Math.Min(3, tab.PresenceColors.Count);
        float mark = x + titleWidth + gitDotRoom + 4.0f;
        float presenceLimit = showTrailing ? close.Min.X : area.Max.X - TAB_PADDING;
        float radius = PRESENCE_DOT * 0.5f;
        for (int person = 0; person < dots && mark + PRESENCE_DOT <= presenceLimit; person++, mark += PRESENCE_STEP)
            list.RoundRect(new UIRect(new(mark, area.Center.Y - radius), new(mark + PRESENCE_DOT, area.Center.Y + radius)),
                radius, tab.PresenceColors[person] * new Vector4(1.0f, 1.0f, 1.0f, alphaScale));
        if (tab.PresenceColors.Count > dots && mark < presenceLimit)
            list.Text(tab.PresenceOverflow,
                new UIRect(new(mark, area.Min.Y), new(presenceLimit, area.Max.Y)), Origin.Left, scale * 0.8f, plain, markup: false);

        // The x on the one that is open and the one under the pointer, a dot on one with changes otherwise. A pinned
        // one always has its pin there (with a dot in it when it has changes), which unpins it
        bool onClose = showTrailing && over && close.Contains(pointer);
        if (onClose)
            list.Box(close, skin.HoverColor);

        if (tab.Pinned)
            list.Symbol(tab.Modified && !onClose ? "pinned-dirty" : "pinned", close.Shrink(new UIEdges(side * 0.12f)), plain);
        else if (Closable && (open || over))
            list.Symbol(tab.Modified && !onClose ? "circle-filled" : "close", close.Shrink(new UIEdges(side * 0.12f)), plain);
        else if (tab.Modified)
            list.Symbol("circle-filled", close.Shrink(new UIEdges(side * 0.12f)), plain);

        // A hairline after the last pinned one, between the ones kept and the rest. Always painted, clear elsewhere,
        // so the quads after it don't shift
        bool lastPinned = tab.Pinned && (index + 1 >= Tabs.Count || !Tabs[index + 1].Pinned);
        float hair = MathF.Round(area.Height * 0.25f);
        list.Rect(new UIRect(new Vector2(area.Max.X - 1.0f, area.Min.Y + hair), new Vector2(area.Max.X, area.Max.Y - hair)), skin.BorderColor with { W = lastPinned && !elevated ? skin.BorderColor.W : 0.0f });
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        pressedTab = TabAt(point);
        pressedClose = pressedTab >= 0 && HasTrailingSlot(pressedTab) && CloseBounds(pressedTab).Contains(point);
        dragged = false;
        draggingTab = false;
        tornOff = false;
        dragStartX = dragPointerX = point.X;
        dragGrabOffsetX = pressedTab >= 0 ? point.X - TabBounds(pressedTab).Min.X : 0.0f;
        if (pressedTab >= 0 && pressedTab < Tabs.Count)
        {
            releasedTab = null;
            Tabs[pressedTab].slideOffset = 0.0f;
            Tabs[pressedTab].slideVelocity = 0.0f;
        }
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        if (pressedTab < 0 || pressedTab >= Tabs.Count || pressedClose)
            return;

        if (OnTearOffDrop is not null)
        {
            bool outside = point.Y < Bounds.Min.Y - TEAR_OFF_ENTER || point.Y > Bounds.Max.Y + TEAR_OFF_ENTER;
            bool inside = point.Y >= Bounds.Min.Y - TEAR_OFF_CANCEL && point.Y <= Bounds.Max.Y + TEAR_OFF_CANCEL;
            if (outside)
            {
                tornOff = true;
                draggingTab = true;
                dragged = true;
                dragPointerX = point.X;
                OnTearOffMove?.Invoke(pressedTab, point);
                return;
            }

            if (tornOff)
            {
                if (inside)
                {
                    tornOff = false;
                    OnTearOffCancel?.Invoke();
                }
                else
                {
                    dragPointerX = point.X;
                    OnTearOffMove?.Invoke(pressedTab, point);
                    return;
                }
            }
        }

        if (OnMoved is null)
            return;

        if (!draggingTab && MathF.Abs(point.X - dragStartX) > DRAG_THRESHOLD)
        {
            draggingTab = true;
            dragged = true;
        }

        if (!draggingTab || Module?.Compositor.Skin is not { } skin)
            return;

        dragPointerX = point.X;
        float draggedWidth = WidthOf(skin, pressedTab);
        float dragCenter = dragPointerX - dragGrabOffsetX + draggedWidth * 0.5f;

        int target = FindDropSlot(skin, pressedTab, dragCenter);
        if (target != pressedTab)
        {
            Move(pressedTab, target);
            pressedTab = target;
            Horizon.Platform.PlatformHaptics.Perform(Horizon.Platform.HapticPattern.Alignment);
        }
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (tornOff)
        {
            int tab = pressedTab;
            pressedTab = -1;
            pressedClose = false;
            dragged = false;
            draggingTab = false;
            tornOff = false;
            releasedTab = null;

            if (tab >= 0 && tab < Tabs.Count)
                OnTearOffDrop?.Invoke(tab, point);
            return;
        }

        if (draggingTab)
        {
            int tab = pressedTab;
            pressedTab = -1;
            pressedClose = false;
            dragged = false;
            draggingTab = false;
            tornOff = false;

            if (tab >= 0 && tab < Tabs.Count && Module?.Compositor.Skin is { } skin)
            {
                float dropLeft = DragLeftFor(skin, tab, point.X);
                float slotLeft = TabBounds(tab).Min.X;
                float delta = dropLeft - slotLeft;
                if (MotionSpeed > 0.0f && MathF.Abs(delta) >= 0.05f)
                {
                    StripTab dropped = Tabs[tab];
                    dropped.slideOffset = delta;
                    dropped.slideVelocity = 0.0f;
                    releasedTab = dropped;
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
                }
                else
                {
                    releasedTab = null;
                }
            }
            return;
        }

        if (!Bounds.Contains(point))
        {
            pressedTab = -1;
            pressedClose = false;
            dragged = false;
        }
    }

    protected internal override void OnPointerCancel()
    {
        bool wasTornOff = tornOff;
        pressedTab = -1;
        pressedClose = false;
        dragged = false;
        draggingTab = false;
        tornOff = false;
        if (wasTornOff)
            OnTearOffCancel?.Invoke();
    }

    protected internal override void OnClick()
    {
        int tab = pressedTab;
        bool close = pressedClose && !dragged;
        pressedTab = -1;
        pressedClose = false;
        dragged = false;
        draggingTab = false;
        tornOff = false;

        if (tab < 0 || tab >= Tabs.Count || TabAt(Pointer) != tab)
            return;

        if (close && HasTrailingSlot(tab) && CloseBounds(tab).Contains(Pointer))
        {
            if (Tabs[tab].Pinned)
                OnUnpin?.Invoke(tab);
            else
                OnClose?.Invoke(tab);
        }
        else
            OnSelected?.Invoke(tab);
    }

    // What a trackpad scrolled the whole-tab strip that didn't add up to a tab yet
    private float tabCarry;

    // Sideways is the strip's own way, the same as the wheel
    protected internal override bool OnScrollX(float delta) => OnScroll(delta);

    protected internal override bool HasOverscroll => overscroll.Active;

    protected internal override bool OnScroll(float delta)
    {
        scrollAnimating = false;
        if (PreciseWheel)
        {
            // By the pixel, or a tab for every notch's worth of it when only whole tabs are shown
            if (HideClippedTabs)
            {
                overscroll.Stop();
                tabCarry += delta;
                if (MathF.Abs(tabCarry) < 1.0f)
                    return true;
                delta = MathF.Sign(tabCarry);
                tabCarry = 0.0f;
            }
            else
            {
                if (Module?.Compositor.Skin is not { } skin)
                    return true;

                float total = TotalTabsWidth(skin);
                TabsWidth = total;
                float maxScroll = MathF.Max(0.0f, total - Bounds.Width);
                float extent = MathF.Max(1.0f, Bounds.Width);
                float move = -delta * UIWheel.NotchUnits;
                float speed = MotionSpeed;

                BeginScrollMotion(overscroll.Active);
                overscroll.Scroll(ref scroll, move, maxScroll, extent, speed);
                scrollSpring.Snap(scroll);
                return true;
            }
        }

        overscroll.Stop();
        if (HideClippedTabs && Module?.Compositor.Skin is { } clippedSkin)
        {
            float start = 0;
            int first = 0;
            while (first < Tabs.Count - 1 && start < scroll - 0.5f)
                start += WidthOf(clippedSkin, first++);
            int next = Math.Clamp(first + (delta > 0 ? -1 : 1), 0, Math.Max(0, Tabs.Count - 1));
            scroll = 0;
            for (int i = 0; i < next; i++) scroll += WidthOf(clippedSkin, i);
            ClampScroll();
        }
        else
        {
            scroll -= delta * WHEEL_STEP;
            ClampScroll();
        }
        scrollSpring.Snap(scroll);
        return true;
    }

    protected internal override bool UsesScrollSpeed => true;

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("text_scale", () => TextScale, value => TextScale = value);
        Expose("max_tab_width", () => MaxTabWidth, value => MaxTabWidth = MathF.Max(0.0f, value));
    }
}
