using Horizon.Content;
using Horizon.Rendering;
using System.Numerics;

using Horizon.Core.Tweening;
using Horizon.HIDL.Runtime;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;
using Horizon.UI.Scripting;

namespace Horizon.UI.Components;

/// <summary>
/// Pages you flip between with a strip of tabs along the top, an options screen, an inventory, an editor's side panel.
/// Every child is a page (anything, usually a stack), the tabs are named by <see cref="Tabs"/> in the same order, and
/// only the <see cref="Selected"/> one is drawn and clickable. The others keep their state and their place in the
/// layout, so nothing jumps about when you flip and the panel is as big as its biggest page.
/// <para>
/// Click a tab to open it, or drive it from a gamepad with <see cref="Next"/> and <see cref="Previous"/> (bumpers are
/// the usual), and put the buttons for that at the ends of the strip with <see cref="PreviousHint"/> and
/// <see cref="NextHint"/>.
/// </para>
/// <code>
/// let tabs = compositor.tabs({ tabs: ["Display", "Look", "Fight"], prev_hint: "[icon:pad_lb]", next_hint: "[icon:pad_rb]" });
/// let display = compositor.stack({ parent: tabs, spacing: 8 });
/// let look = compositor.stack({ parent: tabs, spacing: 8 });
/// let fight = compositor.stack({ parent: tabs, spacing: 8 });
/// </code>
/// </summary>
public class TabPanel : UIComponent
{
    private string[] tabs = [];
    private int selected;
    private IRuntimeValue? changedHandler;

    /// <summary>What every tab is called, in the order of the pages. A page without a name gets "Tab n".</summary>
    public string[] Tabs
    {
        get => tabs;
        set => tabs = value ?? [];
    }

    /// <summary>The page that is open, counted from 0. Clamped to the pages there are.</summary>
    public int Selected
    {
        get => Math.Clamp(selected, 0, Math.Max(0, ChildSpan.Length - 1));
        set => Select(value);
    }

    /// <summary>The page that is open, null for a panel without any.</summary>
    public UIComponent? SelectedPage => ChildSpan.Length > 0 ? ChildSpan[Selected] : null;

    /// <summary>Called with the index of the page whenever another one is opened, from code or by a click.</summary>
    public Action<int>? OnChanged { get; set; }

    /// <summary>
    /// Called with whether it's wanted folded down to its strip of tabs, by the chevron at the right end of the strip (down
    /// while it's open, up while it's folded) and by a tab clicked while it's folded. The chevron is only there while
    /// somebody listens, and the panel doesn't fold itself, whoever listens says so with <see cref="Folded"/> (Hex's
    /// panel under the editor folds itself with nothing wrong as well).
    /// </summary>
    public Action<bool>? OnFold { get; set; }

    /// <summary>
    /// Whether a click on the tab of the page that's showing folds the panel down to its tabs, the way a click on a tab
    /// of a folded panel opens it: the name of what is up is the handle for putting it away and bringing it back. Off
    /// unless asked for, and only with somebody listening for the fold (<see cref="OnFold"/>).
    /// </summary>
    public bool FoldOnSelectedTab { get; set; }

    /// <summary>What the chevron says under the pointer while the panel is open, nothing for nothing.</summary>
    public string FoldTip { get; set; } = string.Empty;

    /// <summary>What the chevron says under the pointer while the panel is folded, nothing for nothing.</summary>
    public string UnfoldTip { get; set; } = string.Empty;

    // How long folding it down or opening it up takes, a drawer's time, see UIComponent.Sliding
    private const float FOLD_TIME = DEFAULT_SLIDE_TIME + 0.04f;
    private const float FOLD_SPRING_RESPONSE = 0.20f;
    private const float FOLD_SPRING_EPSILON = 0.002f;
    private const int PILL_PART = -1;

    // Critically damped fold spring (0 open, 1 folded down to its strip) and how tall it was before any of it was folded away
    private UISpring foldSpring = new(0.0f);
    private bool folded;
    private float openHeight;

    // Matched-geometry sliding selection pill in header-local X coordinates
    private UISpring pillX;
    private UISpring pillW;
    private UISpring pillAlpha = new(1.0f);
    private bool pillReady;

    /// <summary>Current header-local X of the sliding selection pill, exposed for tests.</summary>
    internal float ActivePillX => pillX.Value;

    /// <summary>Current width of the sliding selection pill, exposed for tests.</summary>
    internal float ActivePillWidth => pillW.Value;

    /// <summary>Whether the sliding selection pill is currently animating.</summary>
    internal bool IsActivePillMoving => !pillX.IsSettled || !pillW.IsSettled || !pillAlpha.IsSettled;

    /// <summary>
    /// Whether it's folded down to its strip of tabs, which way the chevron points. It eases there, a little shorter every
    /// tick with whatever's round it making room, its page keeping the height it has open and cut off at the panel's
    /// bottom, so a terminal on it isn't squashed a row at a time. Its <see cref="UIComponent.Size"/> stays what it is
    /// open. Set it with <see cref="Fold"/> to have it get there at once.
    /// </summary>
    public bool Folded
    {
        get => folded;
        set => Fold(value);
    }

    /// <summary>How far folded it is, critically damped, 0 open and 1 down to its strip. For a program sizing things round it by hand.</summary>
    public float FoldAmount => Math.Clamp(foldSpring.Value, 0.0f, 1.0f);

    /// <summary>Whether it's on its way up or down.</summary>
    public bool IsFolding => !foldSpring.IsSettled;

    protected internal override bool LaysOutMoving => base.LaysOutMoving || IsFolding;

    /// <summary>
    /// Folds it down to its strip or opens it up again, eased the way <see cref="Folded"/> says, or at once when it's
    /// told to be instant (a program putting itself back the way it was left) or the UI isn't to move.
    /// </summary>
    public void Fold(bool fold, bool instantly = false)
    {
        folded = fold;
        float target = fold ? 1.0f : 0.0f;
        if (instantly || !UIDrawList.Motion || MotionTime(FOLD_TIME) <= 0.0f)
            foldSpring.Snap(target);
        else
            foldSpring.SetTarget(target);
    }

    public override UIResize GripAt(Vector2 point) => folded ? UIResize.None : base.GripAt(point);

    /// <summary>How tall it is folded, its strip and the room round it.</summary>
    public float FoldedHeight => Module?.Compositor.Skin is { } skin ? HeaderOf(skin) + Spacing * 0.5f + Padding.Total.Y : 0.0f;

    protected override void Update(float dt)
    {
        float speed = MotionSpeed;
        bool animating = false;

        if (!foldSpring.IsSettled)
        {
            if (!UIDrawList.Motion || speed <= 0.0f)
                foldSpring.Snap(folded ? 1.0f : 0.0f);
            else if (foldSpring.Step(dt, response: FOLD_SPRING_RESPONSE, dampingRatio: 1.0f, speedScale: speed, positionEpsilon: FOLD_SPRING_EPSILON))
                animating = true;
        }

        if (ChildSpan.Length > 0 && Module?.Compositor.Skin is { } skin)
        {
            EnsureTabMetrics(skin, TextScaleOf(skin));
            UIRect header = HeaderBounds;
            UIRect selTab = TabBoundsCached(header, Selected);
            float tx = selTab.Min.X - header.Min.X;
            float tw = selTab.Width;
            float ta = folded ? 0.0f : 1.0f;

            if (!pillReady || !UIDrawList.Motion || speed <= 0.0f)
            {
                pillX.Snap(tx);
                pillW.Snap(tw);
                pillAlpha.Snap(ta);
                pillReady = true;
            }
            else
            {
                pillX.SetTarget(tx);
                pillW.SetTarget(tw);
                pillAlpha.SetTarget(ta);
                bool mx = pillX.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.1f);
                bool mw = pillW.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.1f);
                bool ma = pillAlpha.Step(dt, UISpringPreset.Smooth, speed, positionEpsilon: 0.01f);
                if (mx || mw || ma)
                    animating = true;
            }
        }
        else
        {
            pillReady = false;
            pillX.Snap(pillX.Value);
            pillW.Snap(pillW.Value);
            pillAlpha.Snap(0.0f);
        }

        if (animating)
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();

        // The chevron's tooltip while the pointer is on it, the panel's own (none) anywhere else
        if (OnFold is not null && Module is { } module)
            Tooltip = IsHovered && FoldBounds.Contains(module.ToLocal(module.Compositor.Pointer.Position)) ? Folded ? UnfoldTip : FoldTip : string.Empty;

        base.Update(dt);
    }

    /// <summary>
    /// How tall it asks to be, as far folded as it is, when it's <paramref name="open"/> tall open. From its whole height
    /// down to its strip, on whole pixels. For a program fitting things round it by hand before the layout has.
    /// </summary>
    public float FoldedFrom(float open)
    {
        float amount = FoldAmount;
        return amount <= 0.0f ? open : MathF.Round(open + (MathF.Min(FoldedHeight, open) - open) * amount);
    }

    protected override Vector2 Folding(Vector2 desired)
    {
        openHeight = desired.Y;
        return desired with { Y = FoldedFrom(desired.Y) };
    }

    /// <summary>Where the chevron that folds it is, empty while nobody listens for it.</summary>
    public UIRect FoldBounds
    {
        get
        {
            if (OnFold is null)
                return default;

            UIRect header = HeaderBounds;

            // A little wider than tall, so lit it's a pill like the tabs' and not a circle beside them
            float side = MathF.Round(header.Height * 1.4f);
            return new UIRect(new Vector2(header.Max.X - side, header.Min.Y), header.Max);
        }
    }

    /// <summary>How big the names of the tabs are written, 0 for the skin's text size.</summary>
    public float TextScale { get; set; }

    /// <summary>How tall the strip of tabs is, 0 for as tall as a line of text needs.</summary>
    public float HeaderHeight { get; set; }

    /// <summary>Where tabs sit across the header; centered by default for existing layouts.</summary>
    public Origin HeaderAlign { get; set; } = Origin.Center;

    /// <summary>The room between two tabs, and between the strip and the page.</summary>
    public float Spacing { get; set; } = 28.0f;

    /// <summary>
    /// Room inside each tab either side of its title, on top of the quarter of <see cref="Spacing"/> it always has, so
    /// a lit tab's pill isn't tight round its words. Nothing extra by default.
    /// </summary>
    public float TabPadding { get; set; }

    /// <summary>Text (icons and all) written at the left end of the strip, the button that goes back a tab.</summary>
    public string PreviousHint { get; set; } = string.Empty;

    /// <summary>Text written at the right end of the strip, the button that goes on a tab.</summary>
    public string NextHint { get; set; } = string.Empty;

    /// <summary>The colour of the open tab's name and the line under it, null for the skin's accent.</summary>
    public Vector4? AccentColor { get; set; }

    /// <summary>The colour of the names of the tabs that aren't open, null for the skin's text dimmed.</summary>
    public Vector4? Color { get; set; }

    /// <summary>Explicit alias for <see cref="Color"/> (inactive tab label ink colour, not panel background).</summary>
    public Vector4? InactiveTabColor
    {
        get => Color;
        set => Color = value;
    }

    /// <summary>
    /// The layout a page is made from when the program adds pages of its own (<see cref="AddPage"/>), next to this one's
    /// layout. Empty for a panel whose pages are all in its layout.
    /// </summary>
    public string Template { get; set; } = string.Empty;

    protected override bool HitTestVisible => true;

    /// <summary>
    /// Makes a page out of <see cref="Template"/> at the end, with a tab called <paramref name="title"/>, and hands back what
    /// was made. <paramref name="layout"/> is the layout this panel is in, where the template is looked for.
    /// </summary>
    public UILayout AddPage(UILayout layout, string title)
    {
        if (Template.Length == 0)
            throw new InvalidOperationException("A tab panel has pages added to it but doesn't say what from, it needs a template.");

        UILayout page = layout.Instantiate(Template, this);
        string[] named = new string[Math.Max(tabs.Length, ChildSpan.Length)];
        for (int i = 0; i < named.Length; i++)
            named[i] = i < tabs.Length ? tabs[i] : string.Empty;
        named[^1] = title;
        tabs = named;
        return page;
    }

    /// <summary>What the tab of a page says.</summary>
    public string TitleOf(int index) => index < tabs.Length && tabs[index].Length > 0 ? Resolve(tabs[index]) : Numbered(index);

    // "Tab 3" for a page nobody named, made once for each number, it's measured every tick
    private static readonly List<string> numbered = [];

    private static string Numbered(int index)
    {
        lock (numbered)
        {
            while (numbered.Count <= index)
                numbered.Add($"Tab {numbered.Count + 1}");
            return numbered[index];
        }
    }

    /// <summary>Opens a page, wrapping round past either end.</summary>
    public void Select(int index)
    {
        // A layout sets this before its pages exist, so it's only wrapped round once there are some
        int count = ChildSpan.Length;
        int wanted = count == 0 ? Math.Max(0, index) : ((index % count) + count) % count;
        if (wanted == selected)
            return;

        int was = selected;
        selected = wanted;
        ArrivePage(wanted > was ? 1.0f : -1.0f);
        OnChanged?.Invoke(selected);
        InvokeScript(changedHandler, new NumberValue(selected));
    }

    // How long a page opened takes to settle in, and how far it comes from, the way of the tab clicked
    private const float PAGE_TIME = 0.16f, PAGE_SHIFT = 10.0f;

    /// <summary>
    /// Helper method to bring the page just opened in from a little to the side it was picked on, faded up, as quick
    /// as the compositor's AnimationSpeed says. Only once it's on screen, a layout picking its first page moves nothing.
    /// </summary>
    private void ArrivePage(float side)
    {
        if (Module is null || !IsShownInHierarchy || ChildSpan.Length <= selected)
            return;

        float time = MotionTime(PAGE_TIME);
        if (time > 0.0f)
            ChildSpan[selected].SlideIn(new Vector2(side * PAGE_SHIFT, 0.0f), time);
    }

    /// <summary>Opens the next page, back to the first after the last.</summary>
    public void Next() => Select(Selected + 1);

    /// <summary>Opens the page before, round to the last from the first.</summary>
    public void Previous() => Select(Selected - 1);

    /// <summary>Opens whichever page a component is on (a page, or anything inside one). False if it's on none of them.</summary>
    public bool Reveal(UIComponent component)
    {
        for (UIComponent? at = component; at is not null; at = at.Parent)
        {
            if (at.Parent != this)
                continue;

            int index = ChildSpan.IndexOf(at, ReferenceEqualityComparer.Instance);
            if (index < 0)
                return false;

            Select(index);
            return true;
        }

        return false;
    }

    // Folded all the way the page isn't there to be seen or clicked or tabbed to, only its tab. On its way open it is,
    // from the moment it's told: the keyboard put in the page as it's opened (a terminal brought up by a key) was
    // taken back the same tick, the page counted as gone until the fold had eased a step
    protected internal override bool ShowsChild(UIComponent child) => child == SelectedPage && (FoldAmount < 1.0f || !folded);

    private float TextScaleOf(UISkin skin) => TextScale > 0.0f ? TextScale : skin.TextScale;

    private float HeaderOf(UISkin skin) => HeaderHeight > 0.0f ? HeaderHeight : MathF.Round(skin.Font.LineHeight * TextScaleOf(skin) * 1.6f);

    // Cached tab label measurements and prefix offsets so Measure, Paint, TabBounds, and TabAt stay O(N) / O(1)
    private string[] cachedTitles = [];
    private float[] cachedTabWidths = [];
    private float[] cachedTabOffsets = [];
    private UIFont? cachedFont;
    private float cachedScale, cachedSpacing, cachedTabPadding, cachedTotalTabs;
    private int cachedCount;
    private string? cachedPrevHint, cachedNextHint;
    private float cachedPrevWidth, cachedNextWidth;

    /// <summary>Helper method to measure and cache tab widths and prefix offsets only when font, scale, spacing, or titles change.</summary>
    private void EnsureTabMetrics(UISkin skin, float scale)
    {
        int count = ChildSpan.Length;
        bool fontOrScaleChanged = cachedFont != skin.Font || cachedScale != scale;
        bool dirty = fontOrScaleChanged || cachedCount != count || cachedSpacing != Spacing || cachedTabPadding != TabPadding;

        if (!dirty)
        {
            for (int i = 0; i < count; i++)
            {
                if (!ReferenceEquals(cachedTitles[i], TitleOf(i)))
                {
                    dirty = true;
                    break;
                }
            }
        }

        if (dirty)
        {
            if (cachedTitles.Length < count)
            {
                cachedTitles = new string[count];
                cachedTabWidths = new float[count];
                cachedTabOffsets = new float[count];
            }

            float total = 0.0f;
            float offset = 0.0f;
            for (int i = 0; i < count; i++)
            {
                string title = TitleOf(i);
                float width = !fontOrScaleChanged && i < cachedCount && ReferenceEquals(cachedTitles[i], title)
                    ? cachedTabWidths[i]
                    : skin.Font.Measure(title, scale).X;

                cachedTitles[i] = title;
                cachedTabWidths[i] = width;
                cachedTabOffsets[i] = offset;

                float padded = width + TabPadding * 2.0f;
                total += padded + (i > 0 ? Spacing : 0.0f);
                offset += padded + Spacing;
            }

            cachedFont = skin.Font;
            cachedScale = scale;
            cachedSpacing = Spacing;
            cachedTabPadding = TabPadding;
            cachedCount = count;
            cachedTotalTabs = total;
        }

        string prev = Resolve(PreviousHint);
        if (fontOrScaleChanged || !ReferenceEquals(cachedPrevHint, prev))
        {
            cachedPrevHint = prev;
            cachedPrevWidth = prev.Length > 0 ? skin.Font.Measure(prev, scale).X : 0.0f;
        }

        string next = Resolve(NextHint);
        if (fontOrScaleChanged || !ReferenceEquals(cachedNextHint, next))
        {
            cachedNextHint = next;
            cachedNextWidth = next.Length > 0 ? skin.Font.Measure(next, scale).X : 0.0f;
        }
    }

    private UIRect TabBoundsCached(UIRect header, int index)
    {
        float left = header.Center.X - cachedTotalTabs * 0.5f
            + HeaderAlign.ToVector().X * MathF.Max(0.0f, header.Width - cachedTotalTabs - Spacing * 0.5f)
            + cachedTabOffsets[index];
        float width = cachedTabWidths[index] + TabPadding * 2.0f;
        return new UIRect(new Vector2(left - Spacing * 0.25f, header.Min.Y), new Vector2(left + width + Spacing * 0.25f, header.Max.Y));
    }

    protected override Vector2 Measure(UISkin skin)
    {
        // As big as the biggest page, so flipping doesn't make everything around the panel jump
        Vector2 page = Vector2.Zero;
        foreach (var child in ChildSpan)
            page = Vector2.Max(page, child.DesiredSize);

        float scale = TextScaleOf(skin);
        EnsureTabMetrics(skin, scale);

        float strip = cachedCount > 0 ? cachedTotalTabs + Spacing : 0.0f;
        strip += cachedPrevWidth + cachedNextWidth;

        return new Vector2(MathF.Max(page.X, strip), page.Y + HeaderOf(skin) + Spacing * 0.5f) + Padding.Total;
    }

    protected override void Arrange(UIRect content)
    {
        // The pages get everything under the strip, each placed by its own anchor and position like in a panel. Folding,
        // they keep the height they have open and hang off the bottom
        float header = Module?.Compositor.Skin is { } skin ? HeaderOf(skin) + Spacing * 0.5f : 0.0f;
        float tall = MathF.Max(content.Height, openHeight - Padding.Total.Y);
        var pages = new UIRect(new Vector2(content.Min.X, content.Max.Y - tall), new Vector2(content.Max.X, content.Max.Y - header));

        foreach (var child in ChildSpan)
            child.ArrangeTree(child.Place(pages));
    }

    // How much of the way down it's gone by the time its page has faded out, folding or sliding away
    private const float PAGE_FADE = 0.6f;

    // What of the page hangs off the bottom as it folds is cut off there, and the page fades out as it goes and in as it
    // comes back. A terminal on it paints its cells in steps, a tick at a time, and they went down in jumps beside its
    // marks and everything round it gliding
    protected override void PaintChildren(UIDrawList list)
    {
        float gone = MathF.Max(FoldAmount, Sliding ? 1.0f - SlideAmount : 0.0f);
        if (gone <= 0.0f)
        {
            base.PaintChildren(list);
            return;
        }

        list.PushClip(Bounds);
        list.PushVisual(Vector2.Zero, Vector2.One, Vector2.Zero, Math.Clamp(1.0f - gone / PAGE_FADE, 0.0f, 1.0f));
        base.PaintChildren(list);
        list.PopVisual();
        list.PopClip();
    }

    /// <summary>Where the strip of tabs is.</summary>
    public UIRect HeaderBounds => Module?.Compositor.Skin is { } skin
        ? new UIRect(new Vector2(Bounds.Min.X + Padding.Left, Bounds.Max.Y - Padding.Top - HeaderOf(skin)), new Vector2(Bounds.Max.X - Padding.Right, Bounds.Max.Y - Padding.Top))
        : default;

    /// <summary>Where the tab of a page is on screen, in the layout's units. Laid out in the middle of the strip.</summary>
    public UIRect TabBounds(int index)
    {
        if (Module?.Compositor.Skin is not { } skin || index < 0 || index >= ChildSpan.Length)
            return default;

        EnsureTabMetrics(skin, TextScaleOf(skin));
        return TabBoundsCached(HeaderBounds, index);
    }

    /// <summary>The tab at a point in the layout's units, -1 for none. For whoever wants to click one without the pointer (an editor).</summary>
    public int TabAt(Vector2 point)
    {
        if (Module?.Compositor.Skin is not { } skin || ChildSpan.Length == 0)
            return -1;

        EnsureTabMetrics(skin, TextScaleOf(skin));
        UIRect header = HeaderBounds;
        for (int i = 0; i < ChildSpan.Length; i++)
        {
            if (TabBoundsCached(header, i).Contains(point))
                return i;
        }

        return -1;
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        float scale = TextScaleOf(skin);
        UIRect header = HeaderBounds;
        EnsureTabMetrics(skin, scale);

        // The open one in the text's colour on its pill, the accent only when one's given. It was gold, words and an underline
        Vector4 accent = AccentColor ?? skin.TextColor;
        Vector4 dim = Color ?? skin.TextColor * skin.DisabledTint;
        Vector2 pointer = Module is { } module ? module.ToLocal(module.Compositor.Pointer.Position) : default;

        // Shared matched-geometry sliding selection pill across tab header bounds (snaps on first paint, fades cleanly when Folded).
        if (ChildSpan.Length > 0 && (!pillReady || !list.Moves || MotionSpeed <= 0.0f))
        {
            UIRect selTab = TabBoundsCached(header, Selected);
            pillX.Snap(selTab.Min.X - header.Min.X);
            pillW.Snap(selTab.Width);
            pillAlpha.Snap(Folded ? 0.0f : 1.0f);
            pillReady = true;
        }

        list.BeginPart(PILL_PART);
        float alpha = ChildSpan.Length > 0 ? Math.Clamp(pillAlpha.Value, 0.0f, 1.0f) : 0.0f;
        UIRect activeTab = new(
            new Vector2(header.Min.X + pillX.Value, header.Min.Y),
            new Vector2(header.Min.X + pillX.Value + pillW.Value, header.Max.Y));
        UIRect activePill = activeTab.Shrink(new UIEdges(2.0f, 3.0f));
        Vector4 selectionBase = AccentColor ?? skin.Tokens.ResolveSurface(UISurfaceRole.Selection).Fill;
        Vector4 activeFill = selectionBase with { W = (AccentColor is not null ? ListBox.PICKED : selectionBase.W) * alpha };
        list.RoundRect(activePill, skin.Tokens.Metrics.RadiusSm, activeFill);

        for (int i = 0; i < ChildSpan.Length; i++)
        {
            list.BeginPart(i);
            UIRect tab = TabBoundsCached(header, i);
            // Folded no page is showing, so none has the pill of the one open. It kept it and read as a page that was up
            bool open = i == Selected && !Folded;

            // Hover pill only; the open tab fill glides via the shared PILL_PART behind the tabs.
            // Always there, see-through when not lit, or the quads after it shift (ToggleButton has why)
            UIRect pill = tab.Shrink(new UIEdges(2.0f, 3.0f));
            Vector4 hoverFill = skin.Tokens.ResolveSurface(UISurfaceRole.ControlHover).Fill;
            list.RoundRect(pill, skin.Tokens.Metrics.RadiusSm, !open && IsHovered && tab.Contains(pointer) ? hoverFill : hoverFill with { W = 0.0f });

            list.Text(cachedTitles[i], tab, Origin.Center, scale, open ? accent : dim);
        }

        list.EndParts();

        // The chevron that folds it, quiet, lit under the pointer, always painted while it's there so the quads don't shift.
        // Lit the shape a tab is lit, the same way in from the strip's edges, it was a circle beside the tabs' pills
        if (OnFold is not null)
        {
            UIRect fold = FoldBounds;
            bool over = IsHovered && fold.Contains(pointer);
            list.Box(fold.Shrink(new UIEdges(2.0f, 3.0f)), skin.HoverColor with { W = over ? skin.HoverColor.W : 0.0f });
            float side = MathF.Round(fold.Height * 0.5f);
            // In the quiet text's colour, not the disabled tint the unlit tabs have, it's a control and it was barely there
            list.Symbol(Folded ? "chevron-up" : "chevron-down", UIRect.FromCenter(fold.Center, new Vector2(side)), over ? skin.TextColor : skin.Palette.DimText);
        }

        if (PreviousHint.Length > 0)
            list.Text(Resolve(PreviousHint), header, Origin.Left, scale, Vector4.One);
        if (NextHint.Length > 0)
            list.Text(Resolve(NextHint), header, Origin.Right, scale, Vector4.One);
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (!EnabledInHierarchy)
            return;

        if (FoldBounds.Contains(point))
        {
            OnFold?.Invoke(!Folded);
            return;
        }

        // A tab clicked on a folded panel opens it as well as its page
        if (TabAt(point) is >= 0 and var index)
        {
            if (Folded)
                OnFold?.Invoke(false);
            else if (FoldOnSelectedTab && index == Selected && OnFold is not null)
            {
                // The tab of what's already up, pressed again, puts the panel away under its tabs
                OnFold(true);
                return;
            }

            Select(index);
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        // A list of names, or one text with commas in it the way the old layouts wrote it
        Expose("tabs", () => tabs, value => Tabs = value);
        Expose("selected", () => selected, value => Select((int)value));
        Expose("text_scale", () => TextScale, value => TextScale = value);
        Expose("header_height", () => HeaderHeight, value => HeaderHeight = MathF.Max(0.0f, value));
        Expose("header_align", () => UIScript.FromEnum(HeaderAlign), value => HeaderAlign = UIScript.ToEnum<Origin>(value, "header_align"));
        Expose("spacing", () => Spacing, value => Spacing = MathF.Max(0.0f, value));
        Expose("tab_padding", () => TabPadding, value => TabPadding = MathF.Max(0.0f, value));
        Expose("prev_hint", () => PreviousHint, value => PreviousHint = value);
        Expose("next_hint", () => NextHint, value => NextHint = value);
        Expose("accent", () => AccentColor ?? Vector4.Zero, value => AccentColor = value);
        Expose("color", () => Color ?? Vector4.Zero, value => Color = value);
        Expose("template", () => Template, value => Template = value);
        Expose("on_changed", () => changedHandler ?? new NullValue(), value => changedHandler = value);
    }
}
