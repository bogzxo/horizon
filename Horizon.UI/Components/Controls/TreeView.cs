using System.Numerics;

using Horizon.HIDL.Runtime;
using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// One row of a <see cref="TreeView"/> and the rows under it. What a tree shows is a tree of these, handed over and
/// changed by whoever owns it, then <see cref="TreeView.Refresh"/> to have the tree show the change.
/// </summary>
public sealed partial class UITreeItem
{
    /// <summary>What the row says, plain text.</summary>
    public string Text { get; set; } = string.Empty;

    /// <summary>A few words after the text, in the dim colour, how many there are of something or what it is.</summary>
    public string Detail { get; set; } = string.Empty;

    /// <summary>Whether the detail has icons in it to draw, <c>$(arrow-down)</c> and <c>[icon:name]</c>, off for details that hold a name somebody gave something.</summary>
    public bool DetailMarkup { get; set; }

    /// <summary>The colour of the detail, null for the dim one. A key in a list of keys, which is what the row is about.</summary>
    public Vector4? DetailColor { get; set; }

    /// <summary>
    /// A word or two between the text and the detail, always in the dim colour, when something holds for the row (where a
    /// key in a list of keys goes off). The first thing left out when the row is short. Nothing for none.
    /// </summary>
    public string Note { get; set; } = string.Empty;

    /// <summary>The icon in front of the text, a name of <see cref="UISymbols"/>, nothing for none.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>The colour of the icon, null for the colour of the text turned down.</summary>
    public Vector4? IconColor { get; set; }

    /// <summary>The colour of the text, null for the skin's.</summary>
    public Vector4? Color { get; set; }

    /// <summary>Whether the text is bold, Solution Explorer's startup project say.</summary>
    public bool Bold { get; set; }

    /// <summary>What it says under the pointer, nothing for nothing.</summary>
    public string Tooltip { get; set; } = string.Empty;

    /// <summary>
    /// A piece of the text lit behind, from which character for how many, what was found on a line of Find in Files.
    /// A length of 0 for none.
    /// </summary>
    public (int Start, int Length) Mark { get; set; }

    /// <summary>
    /// Pieces of the text written in the accent (or <see cref="LitColor"/>), from which character for how many. The
    /// words a filter found, lit the way the settings page lights them. Null for none.
    /// </summary>
    public IReadOnlyList<(int Start, int Length)>? Lit { get; set; }

    /// <summary>The colour of the <see cref="Lit"/> pieces, null for the skin's accent.</summary>
    public Vector4? LitColor { get; set; }

    /// <summary>A line down the row's left edge in this colour, the bar a changed setting has. Null for none.</summary>
    public Vector4? Edge { get; set; }

    /// <summary>
    /// A small dot where a row with nothing under it would have its chevron, null for none. A file that's open in the
    /// explorer of an editor.
    /// </summary>
    public Vector4? Pip { get; set; }

    /// <summary>Small coloured indicators at the trailing edge of a row.</summary>
    public IReadOnlyList<Vector4>? StatusDots { get; set; }

    /// <summary>
    /// Whether the row is drawn as a button, a box with an edge round it that lights under the pointer, so a row that
    /// does something reads as one (Source Control's Commit under a repository's heading).
    /// </summary>
    public bool Button { get; set; }

    // Cached truncation lengths for text and detail (-1 = fits whole, -2 = empty/hidden, >= 0 = trimmed prefix length before "...")
    // so room/scale changes avoid allocating `text[..low].TrimEnd() + "..."` strings on the paint hot path.
    internal string? fittedOf;
    internal float fittedRoom;
    internal UIFont? fittedFont;
    internal float fittedScale;
    internal int fittedCutLength = -1;
    internal string fitted => fittedOf is null ? string.Empty
        : fittedCutLength < 0 ? fittedOf
        : string.Concat(fittedOf.AsSpan(0, fittedCutLength), "...");

    internal string? detailOf;
    internal float detailRoom;
    internal UIFont? detailFont;
    internal float detailScale;
    internal bool detailMarkup;
    internal string? detailPlain;
    internal int detailCutLength = -2;
    internal string detailFitted => detailCutLength == -2 || detailOf is null ? string.Empty
        : detailCutLength < 0 ? detailOf
        : string.Concat((detailPlain ?? detailOf).AsSpan(0, detailCutLength), "...");

    /// <summary>The rows under it, null for none.</summary>
    public List<UITreeItem>? Children { get; set; }

    /// <summary>Whether it has rows under it that aren't made yet, see <see cref="TreeView.OnExpanding"/>. A chevron either way.</summary>
    public bool Expandable { get; set; }

    /// <summary>Whether its rows are showing.</summary>
    public bool Expanded { get; set; }

    /// <summary>Whatever the owner wants to know it by.</summary>
    public object? Tag { get; set; }

    /// <summary>The row it is under, set by the tree as it shows it, null at the top.</summary>
    public UITreeItem? Parent { get; internal set; }

    /// <summary>Whether it opens, it has rows under it or says it will have.</summary>
    public bool HasChildren => Expandable || Children is { Count: > 0 };

    public UITreeItem()
    { }

    public UITreeItem(string text, string icon = "", object? tag = null)
    {
        Text = text;
        Icon = icon;
        Tag = tag;
    }

    /// <summary>Adds a row under this one and hands it back.</summary>
    public UITreeItem Add(UITreeItem child)
    {
        (Children ??= []).Add(child);
        child.Parent = this;
        return child;
    }
}

/// <summary>
/// A tree of rows that open and close, the explorer of an editor, what a file declares, the parts of something. Every
/// row is painted by the tree itself and only the ones in sight are, which is what a list of hundreds of rows wants (a row
/// a component, made out of a template, was a little program a row and the garbage of every rebuild). Chevrons, guides
/// down the levels, an icon each with a colour of its own, the row under the pointer lit and the selected one in the
/// accent, the wheel, and the keys when it has them (up and down, left closes or goes up a level, right opens or goes
/// down one, enter activates). A click selects and, on a row that opens, opens or closes it.
/// <code>
/// let files = compositor.tree_view({ size: vec(260, 400) });
/// </code>
/// The rows are the program's to hand over, <see cref="Items"/>, and to change and <see cref="Refresh"/>.
/// </summary>
public partial class TreeView : UIComponent
{
    // How thick the line along the top is while it has the keyboard
    private const float FOCUS_LINE = 2.0f;

    // The ring round the whole tree, with the keyboard and no row to ring, a part out of the way of the rows' numbers
    private const int TREE_RING_PART = 0x7F0D;

    private const float DEFAULT_WIDTH = 260.0f, DEFAULT_ROWS = 10.0f;
    private const float ROW_PADDING = 8.0f, BAR_WIDTH = UIScrollBar.WIDTH, LEFT_PAD = 6.0f, ICON_GAP = 4.0f, DETAIL_GAP = 10.0f;
    private const float DOUBLE_CLICK = 0.4f;

    // How strong the guides down the levels are against the text, the faint ones and the lit one of the picked row's level
    private const float GUIDE = 0.1f, GUIDE_LIT = 0.38f;

    // How far in from its top and bottom the rows fade while there are more past that edge, see ScrollPanel.Fade
    private const float FADE = 18.0f;

    // The rows that are showing, every item whose parents are all open, in order, with how deep each is
    private readonly List<(UITreeItem Item, int Depth)> rows = [];
    private List<UITreeItem> items = [];
    private UITreeItem? selected, hovered, lastClicked;
    private float scroll;
    private long lastClickTicks;
    private UIScrollEase ease;
    private bool revealSelected;
    private bool draggingBar;
    private float barGrab;
    private float scrollBarMax;
    private UIRect scrollBarTrack, scrollBarThumb;
    private UIScrollBarState barState;

    private bool ScrollBarMotionAllowed => UIDrawList.Motion && MotionSpeed > 0.0f;

    private bool IsPointerOverBar() =>
        IsHovered && Module is { } module && !scrollBarTrack.IsEmpty
        && ScrollBarGrabZone.Contains(module.ToLocal(module.Compositor.Pointer.Position));

    // The icons the tree draws itself, looked up once, and the skin it was last painted with (for PaintVersion)
    private char chevronRight, chevronDown;
    private UISkin? paintedSkin;

    /// <summary>The rows at the top of the tree. Changed by the owner, then <see cref="Refresh"/>.</summary>
    public List<UITreeItem> Items
    {
        get => items;
        set
        {
            items = value ?? [];
            Refresh();
        }
    }

    /// <summary>The row that is selected, null for none. Setting it shows it.</summary>
    public UITreeItem? Selected
    {
        get => selected;
        set
        {
            if (value != selected)
                alsoSelected.Clear();
            selected = value;
            revealSelected = value is not null;
        }
    }

    /// <summary>Viewport offset for an owner restoring rows after a refresh, without revealing the selection.</summary>
    public float ScrollOffset
    {
        get => scroll;
        set
        {
            ease.Stop();
            scroll = MathF.Max(0, float.IsFinite(value) ? value : 0);
            revealSelected = false;
            revealOnly = null;
            barState.SyncOffset(scroll, ScrollBarMotionAllowed);
        }
    }

    /// <summary>The track as it was last painted, empty when the tree fits.</summary>
    public UIRect ScrollBarTrack => scrollBarTrack;

    /// <summary>The thumb as it was last painted, empty when the tree fits.</summary>
    public UIRect ScrollBarThumb => scrollBarThumb;

    /// <summary>Whether the scrollbar thumb is being dragged right now.</summary>
    public bool IsDraggingBar => draggingBar;

    /// <summary>The colour of the box behind the rows, null for none.</summary>
    public Vector4? Color { get; set; }

    /// <summary>How round the corners of that box are, 0 for the skin's.</summary>
    public float Radius { get; set; }

    /// <summary>How far in a level is.</summary>
    public float Indent { get; set; } = 14.0f;

    /// <summary>How tall a row is, 0 for as tall as a line of the text and a little.</summary>
    public float RowHeight { get; set; }

    /// <summary>The scale of the text, 0 for the skin's.</summary>
    public float TextScale { get; set; }

    /// <summary>Whether lines run down the levels, VS Code's indent guides.</summary>
    public bool Guides { get; set; } = true;

    /// <summary>Whether a click on a row that opens opens it, and not only a click on its chevron.</summary>
    public bool ToggleOnClick { get; set; } = true;

    /// <summary>Whether the tree takes the keyboard when it is clicked. An editor whose shortcuts mustn't be withheld says no.</summary>
    public bool TakesKeys { get; set; } = true;

    /// <summary>
    /// Whether a thin line in the accent runs along its top while it has the keyboard, so which of several things taking
    /// keys has them can be seen (VS Code's focused editor group).
    /// </summary>
    public bool FocusLine { get; set; }

    /// <summary>A click on a row (or the keys selecting one, unless <see cref="ArrowsPress"/> says not).</summary>
    public Action<UITreeItem>? OnPressed { get; set; }

    /// <summary>
    /// Whether the arrows moving the selection press the row they land on, as a click would. No for a tree whose press
    /// does something big (opens a file, goes into a folder), where the arrows only move along and Space presses the row
    /// with the keyboard staying in the tree, VS Code's explorer. Enter is <see cref="OnActivated"/> either way.
    /// </summary>
    public bool ArrowsPress { get; set; } = true;

    /// <summary>Whether the press going on right now came off the keyboard rather than the pointer, for an owner that keeps the keys in the tree then.</summary>
    public bool PressedByKey { get; private set; }

    /// <summary>A double click on a row, or enter on the selected one.</summary>
    public Action<UITreeItem>? OnActivated { get; set; }

    /// <summary>A row opened or closed.</summary>
    public Action<UITreeItem>? OnToggled { get; set; }

    /// <summary>A row is about to open, the time to make the rows under it if they weren't made (<see cref="UITreeItem.Expandable"/>).</summary>
    public Action<UITreeItem>? OnExpanding { get; set; }

    /// <summary>A right click on a row, with where the pointer is.</summary>
    public Action<UITreeItem, Vector2>? OnItemContextMenu { get; set; }

    /// <summary>A right click under the rows, on no row at all, with where the pointer is. The explorer's New File and Refresh.</summary>
    public Action<Vector2>? OnEmptyContextMenu { get; set; }

    /// <summary>
    /// Where a row is on screen right now (in the module's units, like <see cref="UIComponent.Bounds"/>), null if it isn't
    /// showing or is scrolled out of sight. For a test pointing at a row, or something laid over one.
    /// </summary>
    public UIRect? RowBounds(UITreeItem item)
    {
        int index = IndexOf(item);
        if (Module?.Compositor.Skin is not { } skin || index < 0)
            return null;

        float line = LineHeight(skin), wrapLine = WrapLineHeight(skin);
        float height = RowHeightAt(index, line, wrapLine);
        UIRect area = RowsArea(skin);
        float rowTop = area.Max.Y - RowOffsetAt(index, line, wrapLine) + scroll;
        if (rowTop - height < area.Min.Y - 0.5f || rowTop > area.Max.Y + 0.5f)
            return null;

        return new UIRect(new Vector2(Bounds.Min.X, rowTop - height), new Vector2(Bounds.Max.X, rowTop));
    }

    /// <summary>Scrolls a row into sight, if it is showing.</summary>
    public void Reveal(UITreeItem item)
    {
        if (IndexOf(item) >= 0)
            revealOnly = item;
    }

    private UITreeItem? revealOnly;

    /// <summary>The rows that are showing, how many.</summary>
    public int VisibleCount => rows.Count;

    /// <summary>The row showing at a place in the list, for a test or a program going through what is on screen.</summary>
    public UITreeItem VisibleAt(int index) => rows[index].Item;

    public TreeView()
    {
        // A right click is for the row under the pointer, which is selected first, the way every tree does it
        OnContextMenu = point =>
        {
            if (RowAt(point) is not { } at)
            {
                OnEmptyContextMenu?.Invoke(point);
                return;
            }

            // One of several selected keeps them all, the menu is for all of them
            if (!IsSelected(at))
                alsoSelected.Clear();
            else if (at != selected && selected is not null)
                alsoSelected.Add(selected);
            Select(at, notify: false);

            // The keyboard comes with it, so the keys after the menu go to the tree the menu was for. The explorer's row
            // left them in the code and Source Control's took them, depending on the menu
            if (TakesKeys)
                Focus();
            OnItemContextMenu?.Invoke(at, point);
        };
    }

    protected override bool HitTestVisible => true;

    protected internal override bool Focusable => TakesKeys;

    /// <summary>
    /// Shows the rows as they are now, after the owner changed them. Cheap, it goes through the open ones and nothing more.
    /// </summary>
    public void Refresh()
    {
        rows.Clear();
        hasWraps = false;
        foreach (UITreeItem item in items)
            Flatten(item, null, 0);

        // The selected row went away, or into a row that closed
        if (selected is not null && IndexOf(selected) < 0)
            selected = null;
        ForgetHidden();
    }

    private void Flatten(UITreeItem item, UITreeItem? parent, int depth)
    {
        item.Parent = parent;
        if (item.Wraps)
        {
            FlattenNote(item, parent, depth);
            return;
        }

        item.wrapLine = null;
        rows.Add((item, depth));
        if (!item.Expanded || item.Children is null)
            return;

        foreach (UITreeItem child in item.Children)
            Flatten(child, item, depth + 1);
    }

    /// <summary>Opens or closes a row, which the owner hears about.</summary>
    public void Toggle(UITreeItem item)
    {
        if (!item.HasChildren)
            return;

        if (!item.Expanded)
            OnExpanding?.Invoke(item);

        item.Expanded = !item.Expanded;
        Refresh();
        OnToggled?.Invoke(item);
    }

    /// <summary>Opens every row there is, or closes them all.</summary>
    public void ExpandAll(bool open)
    {
        static void Walk(List<UITreeItem>? under, bool open)
        {
            if (under is null) return;
            foreach (UITreeItem item in under)
            {
                if (item.HasChildren) item.Expanded = open;
                Walk(item.Children, open);
            }
        }

        Walk(items, open);
        Refresh();
    }

    private float LineHeight(UISkin skin) => RowHeight > 0.0f ? RowHeight : MathF.Max(skin.RowHeight, MathF.Round(skin.Font.LineHeight * ScaleOf(skin) + ROW_PADDING));

    private float ScaleOf(UISkin skin) => TextScale > 0.0f ? TextScale : skin.TextScale;

    private float Travel(UISkin skin) => MathF.Max(0.0f, TotalRowsHeight(LineHeight(skin), WrapLineHeight(skin)) - RowsArea(skin).Height);

    /// <summary>The row at a point in the module's units, null for none (under the rows, or the titles of a table).</summary>
    public UITreeItem? RowAt(Vector2 point)
    {
        if (Module?.Compositor.Skin is not { } skin)
            return null;

        // Under the titles of a table, they aren't a row
        UIRect area = RowsArea(skin);
        if (!area.Contains(point))
            return null;

        int row = RowIndexAtOffset(area.Max.Y - point.Y + scroll, LineHeight(skin), WrapLineHeight(skin));
        return row >= 0 && row < rows.Count ? rows[row].Item : null;
    }

    private int IndexOf(UITreeItem? item)
    {
        for (int i = 0; i < rows.Count; i++)
        {
            if (rows[i].Item == item)
                return i;
        }

        return -1;
    }

    private void Select(UITreeItem item, bool notify)
    {
        selected = item;
        revealSelected = true;
        if (notify)
            OnPressed?.Invoke(item);
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        if (scrollBarTrack.IsEmpty || !ScrollBarGrabZone.Contains(point))
        {
            draggingBar = false;
        }
        else
        {
            float top = scrollBarThumb.Max.Y;
            float length = scrollBarThumb.Height;
            draggingBar = true;
            barGrab = point.Y <= top && point.Y >= top - length ? top - point.Y : length * 0.5f;
            DragScrollBar(point);
            return;
        }

        // A press anywhere else in the tree is done with the row's name typed over (kept when it's all right) and with
        // what was typed to find a row
        if (edited is not null && editBox is not null)
        {
            editProblem = editCheck?.Invoke(editBox.Text) ?? string.Empty;
            EndEdit(keep: editProblem.Length == 0);
        }
        ClearFind();
        heldRow = null;
        pendingToggle = null;

        // A title of a table pressed sorts by its column, the owner does the sorting
        if (PressHeader(point))
            return;

        if (RowAt(point) is not { } at || Module?.Compositor.Skin is not { } skin)
            return;
        if (IsPassiveNote(at))
            return;

        // A button on the row does what it does and leaves the row as it was, the way VS Code's stage button does
        if (PressAction(at, point))
            return;

        int depth = rows[IndexOf(at)].Depth;
        float chevron = Bounds.Min.X + LEFT_PAD + depth * Indent;
        bool onChevron = point.X >= chevron - 2.0f && point.X <= chevron + LineHeight(skin) * 0.6f + 2.0f;

        // Clicking the expand/collapse chevron always toggles immediately without counting as a row double-click
        // (so repeated clicks in place without moving the mouse always toggle).
        if (at.HasChildren && onChevron)
        {
            lastClicked = null;
            lastClickTicks = 0;
            Select(at, notify: true);
            Toggle(at);
            return;
        }

        // A second click on the same row soon enough is a double click (wall-clock based so idle UI frames don't stall it).
        long nowTicks = System.Diagnostics.Stopwatch.GetTimestamp();
        double sinceLastClick = lastClickTicks == 0
            ? double.MaxValue
            : (nowTicks - lastClickTicks) / (double)System.Diagnostics.Stopwatch.Frequency;
        bool twice = at == lastClicked && sinceLastClick < DOUBLE_CLICK;
        lastClicked = at;
        lastClickTicks = nowTicks;

        if (twice)
        {
            OnActivated?.Invoke(at);
            return;
        }

        if (PickMany(at))
            return;

        Select(at, notify: true);
        HoldRow(at, point);

        // A folder of a tree whose rows can be dragged opens as the press is let go, so one dragged off doesn't open
        if (at.HasChildren && ToggleOnClick && CanDrag)
            pendingToggle = at;
        else if (at.HasChildren && ToggleOnClick)
            Toggle(at);
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        DragScrollBar(point);
        DragRows(point);
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        draggingBar = false;
        if (dragging)
        {
            DropRows();
        }
        else if (pendingToggle is { } folder && RowAt(point) == folder)
        {
            Toggle(folder);
        }

        heldRow = null;
        pendingToggle = null;
    }

    private UIRect ScrollBarGrabZone => scrollBarTrack.IsEmpty
        ? default
        : new UIRect(new Vector2(scrollBarTrack.Min.X - BAR_WIDTH * 0.5f, scrollBarTrack.Min.Y),
            new Vector2(Bounds.Max.X, scrollBarTrack.Max.Y));

    private void DragScrollBar(Vector2 point)
    {
        if (!draggingBar || scrollBarTrack.IsEmpty || scrollBarThumb.IsEmpty)
            return;

        float travel = scrollBarTrack.Height - scrollBarThumb.Height;
        if (travel <= 0.0f)
            return;

        float thumbTop = point.Y + barGrab;
        float share = Math.Clamp((scrollBarTrack.Max.Y - thumbTop) / travel, 0.0f, 1.0f);
        ease.Stop();
        scroll = share * scrollBarMax;
        revealSelected = false;
        revealOnly = null;
        barState.SyncOffset(scroll, ScrollBarMotionAllowed);
    }

    protected internal override bool OnScroll(float delta)
    {
        if (Module?.Compositor.Skin is not { } skin || Travel(skin) <= 0.0f)
            return false;

        // A trackpad moves it by the pixel, the way a finger's drag does
        if (PreciseWheel)
        {
            // and gives at the ends the way a Mac's own lists do
            if (!ease.Precise(ref scroll, -delta * UIWheel.NotchUnits, Travel(skin), Bounds.Height, MotionSpeed))
                return false;

            revealSelected = false;
            barState.NoteScroll(scroll, ScrollBarMotionAllowed);
            return true;
        }

        BeginScrollMotion(ease.Goal is not null || ease.Over.Active);
        ease.Wheel(scroll, -delta * LineHeight(skin) * 3.0f, Travel(skin));
        barState.NoteScroll(scroll, ScrollBarMotionAllowed);
        return true;
    }

    protected internal override bool OnPan(Vector2 delta)
    {
        if (Module?.Compositor.Skin is not { } skin)
            return false;
        float max = Travel(skin);
        if (max <= 0 || delta.Y == 0
            || (delta.Y < 0 && scroll <= 0) || (delta.Y > 0 && scroll >= max))
            return false;

        ease.Stop();
        scroll = Math.Clamp(scroll + delta.Y, 0, max);
        revealSelected = false;
        revealOnly = null;
        barState.NoteScroll(scroll, ScrollBarMotionAllowed);
        return true;
    }

    protected internal override bool TakesEmptyPaste => OnKey is not null;

    protected internal override void OnPaste(string text)
    {
        if (selected is { } picked)
            OnKey?.Invoke(picked, UIKeyboard.PASTE);
    }

    protected internal override void OnTextInput(char character)
    {
        // The owner has first go at a key, a row of its own can mean something by it
        if (selected is { } picked && OnKey?.Invoke(picked, character) == true)
            return;

        if (FindKey(character))
            return;

        int at = IndexOf(selected);
        PressedByKey = true;
        try
        {
            switch (character)
            {
                case UIKeyboard.UP when rows.Count > 0:
                    Select(rows[Math.Max(0, at - 1)].Item, notify: ArrowsPress);
                    break;

                case UIKeyboard.DOWN when rows.Count > 0:
                    Select(rows[Math.Min(rows.Count - 1, at + 1)].Item, notify: ArrowsPress);
                    break;

                case UIKeyboard.LEFT when selected is { } item:
                    if (item.Expanded && item.HasChildren) Toggle(item);
                    else if (item.Parent is { } parent) Select(parent, notify: ArrowsPress);
                    break;

                case UIKeyboard.RIGHT when selected is { } item:
                    if (item.HasChildren && !item.Expanded) Toggle(item);
                    else if (item.Expanded && item.Children is [var first, ..]) Select(first, notify: ArrowsPress);
                    break;

                case ' ' when selected is { } item && !ArrowsPress:
                    OnPressed?.Invoke(item);
                    break;

                case UIKeyboard.ENTER when selected is { } item:
                    OnActivated?.Invoke(item);
                    break;
            }
        }
        finally
        {
            PressedByKey = false;
        }
    }

    protected internal override bool OnEscape()
    {
        // A drag, a name typed over and what's typed to find a row go first, one at a time
        if (dragging)
        {
            CancelDrag();
            return true;
        }

        if (edited is not null)
        {
            EndEdit(keep: false);
            return true;
        }

        if (findShown.Length > 0)
        {
            ClearFind();
            return true;
        }

        return selected is { } item && OnKey?.Invoke(item, UIKeyboard.ESCAPE) == true;
    }
    protected internal override bool UsesScrollSpeed => true;

    protected internal override bool HasOverscroll => ease.Over.Active;

    protected internal override bool? ScrollEnd(float delta) =>
        Module?.Compositor.Skin is not { } skin || Travel(skin) <= 0.0f ? null
            : ease.Over.Active ? false : delta > 0.0f ? scroll <= 0.5f : scroll >= Travel(skin) - 0.5f;

    // A finger on the bar drags the bar, anywhere else it scrolls the rows
    protected internal override bool KeepsTouchDrag(Vector2 point) => (!scrollBarTrack.IsEmpty && ScrollBarGrabZone.Contains(point)) || base.KeepsTouchDrag(point);

    protected override void Update(float dt)
    {
        RewrapNotes();
        float scrollDt = ScrollMotionDelta(dt);
        scroll = ease.Step(scroll, scrollDt);
        ease.Over.Step(scrollDt, MotionSpeed);

        // The tooltip is the one of the row under the pointer, a string the item has, nothing made
        Vector2 pointer = Module is { } module ? module.ToLocal(module.Compositor.Pointer.Position) : default;
        hovered = Module is not null && IsHovered ? RowAt(pointer) : null;
        Tooltip = hovered?.Tooltip ?? string.Empty;
        UpdateActions(pointer);
        UpdateHeader(pointer);
        UpdateFind();
        UpdateEdit();
        UpdateDrag(dt, pointer);

        bool motionAllowed = ScrollBarMotionAllowed;
        barState.SyncOffset(scroll, motionAllowed);
        bool hasBar = !scrollBarTrack.IsEmpty;
        bool keepLit = hasBar && (draggingBar || IsPointerOverBar());
        bool activeScroll = hasBar && (ease.Goal is not null || ease.Over.Active);
        if (barState.Step(dt, keepLit, activeScroll, motionAllowed))
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
    }

    protected override Vector2 Measure(UISkin skin) => new(DEFAULT_WIDTH, LineHeight(skin) * DEFAULT_ROWS);

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        paintedSkin = skin;
        float line = LineHeight(skin), wrapLine = WrapLineHeight(skin), scale = ScaleOf(skin);

        // The rows go under the titles of a table, all of it otherwise
        UIRect whole = Bounds, bounds = RowsArea(skin);

        if (chevronRight == default)
        {
            UISymbols.TryGet("chevron-right", out chevronRight);
            UISymbols.TryGet("chevron-down", out chevronDown);
        }

        // The selected row brought into sight once, after the keys or the owner moved it
        float travel = Travel(skin);
        UITreeItem? reveal = revealOnly ?? (revealSelected ? selected : null);
        revealOnly = null;
        if (IndexOf(reveal) is >= 0 and var shown)
        {
            // Eased there when it's a row or a few the keys went, gone to at once when it's further than the tree is
            // tall (a file revealed far down). It jumped a row a press, and the rows smeared across the jump
            float top = RowOffsetAt(shown, line, wrapLine), bottom = top + RowHeightAt(shown, line, wrapLine), from = ease.Goal ?? scroll;
            float? wanted = top < from ? top : bottom > from + bounds.Height ? bottom - bounds.Height : null;
            if (wanted is { } goal && MathF.Abs(goal - scroll) > bounds.Height)
            {
                scroll = goal;
                ease.Stop();
            }
            else if (wanted is { } near)
            {
                ease.To(near, travel);
            }
        }
        revealSelected = false;
        scroll = Math.Clamp(scroll, 0.0f, travel);
        ease.Clamp(travel);

        bool scrolls = travel > 0.0f;
        float right = bounds.Max.X;
        float icon = MathF.Round(line * 0.62f);

        Vector4 text = skin.TextColor;
        Vector4 dim = text with { W = text.W * 0.55f };
        Vector4 guide = text with { W = text.W * GUIDE };
        Vector4 guideLit = text with { W = text.W * GUIDE_LIT };
        bool keyed = IsFocused && TakesKeys && EnabledInHierarchy;
        bool ringed = Module?.Compositor.FocusVisible == true;

        // What's picked is the theme's selection while the tree has the keyboard, and a quiet grey while it hasn't, so
        // which of the side and the code the keys go to can be told from the rows, VS Code's active and inactive selection
        Vector4 lit = keyed ? skin.Palette.Selection : text with { W = ListBox.PICKED };

        // The guide of the level the picked row is on is lit, the rest stay faint, so where that level starts and ends
        // can be followed down a long folder
        UITreeItem? litLevel = selected?.Parent;
        int litDepth = -1;
        for (UITreeItem? up = litLevel; up is not null; up = up.Parent)
            litDepth++;

        if (Color is { } behind)
        {
            if (Radius > 0.0f) list.RoundRect(whole, Radius, behind);
            else list.Box(whole, behind);
        }

        list.PushClip(bounds);
        float fade = MathF.Min(FADE, bounds.Height * 0.25f);
        list.PushFade(bounds, MathF.Min(fade, scroll), MathF.Min(fade, travel - scroll));

        // Stretched past an end it shows more of what's next to the rows in sight, see UIOverscroll
        int beyond = ease.Over.Stretch == 0.0f ? 0 : (int)(MathF.Abs(ease.Over.Stretch) / line) + 1;
        int first = hasWraps ? 0 : Math.Max(0, (int)(scroll / line) - beyond);
        int last = hasWraps ? rows.Count - 1 : Math.Min(rows.Count - 1, (int)(scroll / line) + (int)(bounds.Height / line) + 1 + beyond);
        float beyondPx = beyond * line;

        // The rows move by the scroll as one, on whole pixels, see UIDrawList.PushFrame
        bool stretched = ease.Over.Begin(list, bounds);
        list.PushFrame(new Vector2(0.0f, scroll));
        bool rowRinged = false;
        float rowCursor = hasWraps ? 0.0f : first * line;
        for (int i = first; i <= last; i++)
        {
            var (item, depth) = rows[i];
            float rowHeight = RowHeightAt(i, line, wrapLine);
            float rowTop = bounds.Max.Y - rowCursor + scroll;
            rowCursor += rowHeight;
            if (hasWraps && (rowTop < bounds.Min.Y - beyondPx || rowTop - rowHeight > bounds.Max.Y + beyondPx))
                continue;

            UIRect row = new(new Vector2(bounds.Min.X, rowTop - rowHeight), new Vector2(right, rowTop));

            // By the row, not by where on screen it is, or every scroll had the letters of one row blended with another's
            list.BeginPart(i);

            // The highlight is always there, see-through on a row that isn't lit. A row's quads are blended with the same
            // row's of the tick before, and one that came and went with the pointer had the letters blended with the wrong
            // quads and smeared across the tree as the pointer swept over it
            UIRect pill = UIRowChrome.InsetRow(row, skin);
            bool passiveNote = IsPassiveNote(item);
            // A row the rows dragged would go into is lit in the accent, and what's showing under it fainter
            bool into = !passiveNote && dragging && drop is { } aimed && aimed.Into == item;
            Vector4 pillColor = passiveNote ? skin.HoverColor with { W = 0.0f }
                : IsSelected(item) && !into ? lit
                : into ? skin.AccentColor with { W = 0.22f }
                : InDrop(item) ? skin.AccentColor with { W = 0.09f }
                : item == hovered && !dragging ? skin.Tokens.ResolveSurface(UISurfaceRole.ControlHover).Fill : skin.HoverColor with { W = 0.0f };
            bool styled = !passiveNote && !dragging
                && (IsSelected(item)
                    ? list.Surface("selection", keyed ? UISurfaceState.Selected : UISurfaceState.SelectedUnfocused, pill)
                    : item == hovered && list.Surface("selection", UISurfaceState.Hover, pill));
            if (!styled)
                list.RoundRect(pill, skin.Tokens.Metrics.RadiusSm, pillColor);

            // A row that's a button has a box of its own over that. A row is one or it isn't for as long as it's there, so
            // its quads don't come and go under the pointer
            if (item.Button)
            {
                list.RoundRect(pill, skin.Tokens.Metrics.RadiusSm, skin.Tokens.ResolveSurface(UISurfaceRole.ControlHover).Fill);
                list.RoundOutline(pill, skin.Tokens.Metrics.RadiusSm, skin.Tokens.Metrics.BorderWidth, skin.BorderColor);
            }

            // The picked row of a tree with the keyboard has a ring of what has the keyboard round it, the keys go there.
            // Tab into the keys window's list had nothing on screen change. Only once the keys moved about, the click on
            // the explorer's icon that gave it the keyboard rang its first row. Always painted, see-through when not wanted
            bool rings = !passiveNote && item == selected && keyed && ringed;
            rowRinged |= rings;
            list.RoundOutline(pill, skin.Tokens.Metrics.RadiusSm, skin.Tokens.Metrics.FocusRingWidth, into ? skin.AccentColor : skin.Palette.Highlight with { W = rings ? 1.0f : 0.0f });

            // A line down every level this row is inside of, through the middle of where that level's chevron is
            float x = bounds.Min.X + LEFT_PAD;
            if (Guides)
            {
                // The row's own ancestor at the lit level, walked up to once a row and only for a row deep enough
                UITreeItem? under = null;
                if (litDepth >= 0 && depth > litDepth)
                {
                    under = item.Parent;
                    for (int up = depth - 1; up > litDepth && under is not null; up--)
                        under = under.Parent;
                }

                for (int level = 0; level < depth; level++)
                {
                    float at = MathF.Round(x + level * Indent + icon * 0.5f);
                    bool lights = level == litDepth && under is not null && under == litLevel;
                    list.Rect(new UIRect(new Vector2(at, row.Min.Y), new Vector2(at + 1.0f, row.Max.Y)), lights ? guideLit : guide);
                }
            }

            x += depth * Indent;
            if (item.HasChildren)
            {
                list.Symbol(item.Expanded ? chevronDown : chevronRight, new UIRect(new Vector2(x, row.Center.Y - icon * 0.5f), new Vector2(x + icon, row.Center.Y + icon * 0.5f)), dim);
            }
            else
            {
                // Where the chevron would be, the row's dot, always painted and see-through without one
                float pip = MathF.Max(4.0f, MathF.Round(icon * 0.3f));
                Vector2 middle = new(MathF.Round(x + icon * 0.5f), MathF.Round(row.Center.Y));
                list.RoundRect(new UIRect(middle - new Vector2(pip * 0.5f), middle + new Vector2(pip * 0.5f)), pip * 0.5f, item.Pip ?? dim with { W = 0.0f });
            }
            x += icon + ICON_GAP;

            if (item.Icon.Length > 0)
            {
                list.Symbol(item.Icon, new UIRect(new Vector2(x, row.Center.Y - icon * 0.5f), new Vector2(x + icon, row.Center.Y + icon * 0.5f)), item.IconColor ?? dim);
                x += icon + ICON_GAP;
            }

            // A table's row, each text in its column (TreeView.Columns), the buttons over its right end
            if (HasColumns)
            {
                PaintCells(list, item, row, x, scale, text, dim);
                PaintActions(list, item, row, 0.0f, icon, text);
                continue;
            }

            // As much of the text as there's room for with its detail after it, cut short with dots rather than off at the
            // edge of the tree, a long line found by Find in Files ran under the side's edge
            // The text comes first, a detail that won't fit beside all of it gets at most a third of the row, cut short
            // itself. A variable's value was cut off to leave its whole type there, "box = geomet...  geometry.shapes.Rect"
            // The badge has its own room at the right end, and while inline actions show the row fits to ActionsLeft so ellipses stay intact
            float badge = BadgeWidth(item, skin, scale);
            bool actions = ShowsActions(item);
            float contentRight = actions ? ActionsLeft(item, row, badge) : right - LEFT_PAD - badge;
            float room = MathF.Max(0.0f, contentRight - x);
            // The text, the detail and the note each measured once a row, the text only when there's one of the others to
            // fit beside it
            string displayText = item.wrapLine ?? item.Text;
            float detailWidth = item.Detail.Length > 0 ? skin.Font.Measure(item.Detail, scale, item.DetailMarkup).X + DETAIL_GAP : 0.0f;
            Vector2 noteSize = item.Note.Length > 0 ? skin.Font.Measure(item.Note, scale, markup: false) : default;
            float textWidth = detailWidth > 0.0f || item.Note.Length > 0 ? skin.Font.Measure(displayText, scale, markup: false).X : 0.0f;
            if (detailWidth > 0.0f && textWidth + detailWidth > room)
                detailWidth = MathF.Min(detailWidth, room * DETAIL_MOST);

            // The note goes between them while all of the text fits beside it, and is the first thing given up when it doesn't
            float noteWidth = item.Note.Length > 0 ? noteSize.X + DETAIL_GAP : 0.0f;
            if (noteWidth > 0.0f && textWidth + detailWidth + noteWidth > room)
                noteWidth = 0.0f;
            int cutLength = FittedCutLength(item, skin, scale, room - detailWidth);
            bool truncated = cutLength >= 0;
            ReadOnlySpan<char> rowPrefix = truncated ? displayText.AsSpan(0, cutLength) : displayText.AsSpan();
            Vector2 prefixMeasure = skin.Font.Measure(rowPrefix, scale, markup: false);
            float dotsWidth = truncated ? skin.Font.Measure(CUT, scale, markup: false).X : 0.0f;
            float rowWidth = item.Bold
                ? skin.Font.MeasureLine(rowPrefix, scale, UITextStyle.Bold, default) + (truncated ? skin.Font.MeasureLine(CUT, scale, UITextStyle.Bold, default) : 0.0f)
                : prefixMeasure.X + dotsWidth;
            float rowTextHeight = prefixMeasure.Y > 0.0f ? prefixMeasure.Y : skin.Font.LineHeight * scale;
            Vector2 size = new(rowWidth, rowTextHeight);
            float baseline = MathF.Round(row.Center.Y + size.Y * 0.5f);

            // Keep the clip guard when actions show so tiny rooms or bold advance never bleed into the action buttons
            if (actions)
                list.PushClip(new UIRect(row.Min, new Vector2(contentRight, row.Max.Y)));

            // What was found lit behind it, the colour of a selection, where it still is after any cut
            if (item.Mark.Length > 0 && item.Mark.Start >= 0 && item.Mark.Start + item.Mark.Length <= rowPrefix.Length)
            {
                float from = x + skin.Font.Measure(rowPrefix[..item.Mark.Start], scale, markup: false).X;
                float width = skin.Font.Measure(rowPrefix.Slice(item.Mark.Start, item.Mark.Length), scale, markup: false).X;
                var found = new UIRect(new Vector2(from - 1.0f, row.Center.Y - size.Y * 0.5f - 1.0f), new Vector2(from + width + 1.0f, row.Center.Y + size.Y * 0.5f + 1.0f));
                list.RoundRect(found, 3.0f, skin.Palette.Selection);
            }

            if (TypeToFind)
                PaintFound(list, skin, rowPrefix, x, row, scale, size.Y);

            if (item.Lit is { Count: > 0 } pieces)
            {
                PaintLit(list, rowPrefix, pieces, new Vector2(x, baseline), scale, item.Color ?? text, item.LitColor ?? skin.AccentColor);
                if (truncated)
                    list.Text(CUT, new Vector2(x + prefixMeasure.X, baseline), scale, item.Color ?? text, markup: false);
            }
            else if (item.Bold)
            {
                if (!rowPrefix.IsEmpty)
                    list.Text(rowPrefix, new Vector2(x, baseline), scale, item.Color ?? text, false, UITextStyle.Bold, default);
                if (truncated)
                    list.Text(CUT, new Vector2(x + skin.Font.MeasureLine(rowPrefix, scale, UITextStyle.Bold, default), baseline), scale, item.Color ?? text, false, UITextStyle.Bold, default);
            }
            else
            {
                if (!rowPrefix.IsEmpty)
                    list.Text(rowPrefix, new Vector2(x, baseline), scale, item.Color ?? text, markup: false);
                if (truncated)
                    list.Text(CUT, new Vector2(x + prefixMeasure.X, baseline), scale, item.Color ?? text, markup: false);
            }

            // A changed one's bar down the left edge, the way a changed setting's row has it
            if (item.Edge is { } edge)
                list.Rect(new UIRect(new Vector2(bounds.Min.X + 1.0f, row.Min.Y + 1.0f), new Vector2(bounds.Min.X + 4.0f, row.Max.Y - 1.0f)), edge);

            if (noteWidth > 0.0f)
            {
                list.Text(item.Note, new Vector2(x + size.X + DETAIL_GAP, MathF.Round(row.Center.Y + noteSize.Y * 0.5f)), scale, dim, markup: false);
            }

            if (item.Detail.Length > 0)
            {
                int detailCut = FittedDetailCutLength(item, skin, scale, contentRight - (x + size.X + noteWidth + DETAIL_GAP), out string detailSource);
                if (detailCut != -2)
                {
                    float detailX = x + size.X + noteWidth + DETAIL_GAP;
                    Vector4 detailCol = item.DetailColor ?? dim;
                    if (detailCut < 0)
                    {
                        Vector2 detail = skin.Font.Measure(detailSource, scale, item.DetailMarkup);
                        list.Text(detailSource, new Vector2(detailX, MathF.Round(row.Center.Y + detail.Y * 0.5f)), scale, detailCol, item.DetailMarkup);
                    }
                    else
                    {
                        ReadOnlySpan<char> detailPrefix = detailSource.AsSpan(0, detailCut);
                        Vector2 detailPrefixSize = skin.Font.Measure(detailPrefix, scale, markup: false);
                        float detailY = MathF.Round(row.Center.Y + (detailPrefixSize.Y > 0.0f ? detailPrefixSize.Y : skin.Font.LineHeight * scale) * 0.5f);
                        if (!detailPrefix.IsEmpty)
                            list.Text(detailPrefix, new Vector2(detailX, detailY), scale, detailCol, markup: false);
                        list.Text(CUT, new Vector2(detailX + detailPrefixSize.X, detailY), scale, detailCol, markup: false);
                    }
                }
            }

            if (actions)
                list.PopClip();

            PaintBadge(list, item, row, scale, dim);
            PaintActions(list, item, row, badge, icon, text);
        }

        list.PopFrame();
        if (stretched)
            UIOverscroll.End(list);
        list.EndParts();
        list.PopFade();
        list.PopClip();

        // Tab into a tree with nothing picked, or its picked row scrolled away, rang nothing at all, so the tree itself is
        // rung, inside its edge, until a row is picked to ring instead
        if (keyed && ringed)
        {
            if (!rowRinged)
            {
                list.BeginPart(TREE_RING_PART);
                list.RoundOutline(whole.Shrink(new UIEdges(FOCUS_RING_WIDTH)), skin.CornerRadius, FOCUS_RING_WIDTH, skin.Palette.Highlight);
                list.EndParts();
            }

            ShowingFocus();
        }

        PaintHeader(list, skin, right, icon, scale);
        PaintEdit(list, skin, bounds, scale);
        PaintDrag(list, skin, bounds, right, scale);
        PaintFindBox(list, skin, bounds, right, scale);

        // The keyboard's in it, in the colour the keyboard is everywhere, the accent's for what's picked
        if (FocusLine && IsFocused)
            list.Rect(new UIRect(new Vector2(whole.Min.X, whole.Max.Y - 1.0f), whole.Max), skin.Palette.Highlight with { W = 0.55f });

        // A thin bar along the right says how much of the tree is in sight, and where
        if (scrolls)
        {
            float proportionalThumb = bounds.Height * bounds.Height / (bounds.Height + travel);
            float thumbLength = MathF.Min(bounds.Height, MathF.Max(UIScrollBar.MIN_THUMB, proportionalThumb));
            float thumbTravel = bounds.Height - thumbLength;
            scrollBarMax = travel;
            float barTop = bounds.Max.Y - thumbTravel * (scroll / travel);
            float barRight = bounds.Max.X - BAR_WIDTH * 0.5f;
            scrollBarTrack = new UIRect(new Vector2(barRight - BAR_WIDTH, bounds.Min.Y), new Vector2(barRight, bounds.Max.Y));
            scrollBarThumb = new UIRect(new Vector2(barRight - BAR_WIDTH, barTop - thumbLength), new Vector2(barRight, barTop));
            bool barLit = draggingBar || IsPointerOverBar();
            float visibility = barState.Shown(barLit);
            UIScrollBar.Paint(list, barRight, bounds.Min.Y, bounds.Max.Y, barTop, thumbLength,
                UIScrollBar.Width(BAR_WIDTH, barLit ? 1.0f : 0.0f), barLit ? 1.0f : 0.0f, draggingBar, skin.TextColor, visibility);
        }
        else
        {
            scrollBarMax = 0.0f;
            scrollBarTrack = scrollBarThumb = default;
        }
    }

    // A row's text in runs, the lit pieces in their colour and the rest in the text's. Pieces past where the text was cut
    // short are left out, two that overlap make one run
    private static void PaintLit(UIDrawList list, ReadOnlySpan<char> rowText, IReadOnlyList<(int Start, int Length)> pieces, Vector2 at, float scale, Vector4 color, Vector4 litColor)
    {
        static bool IsLit(IReadOnlyList<(int Start, int Length)> pieces, int index)
        {
            for (int i = 0; i < pieces.Count; i++)
            {
                if (index >= pieces[i].Start && index < pieces[i].Start + pieces[i].Length)
                    return true;
            }

            return false;
        }

        UISkin skin = list.Skin;
        int start = 0;
        while (start < rowText.Length)
        {
            bool lit = IsLit(pieces, start);
            int end = start + 1;
            while (end < rowText.Length && IsLit(pieces, end) == lit)
                end++;

            float from = start == 0 ? 0.0f : skin.Font.Measure(rowText[..start], scale, markup: false).X;
            list.Text(rowText.Slice(start, end - start), new Vector2(at.X + from, at.Y), scale, lit ? litColor : color, markup: false);
            start = end;
        }
    }

    // The dots a row cut short ends with
    private const string CUT = "...";

    // The most of a row a detail gets when the row's too short for all of both
    private const float DETAIL_MOST = 0.34f;

    // A row's detail cut length (-2 = hidden, -1 = full, >= 0 = trimmed prefix length before "..."), zero allocations on plain text.
    private static int FittedDetailCutLength(UITreeItem item, UISkin skin, float scale, float room, out string source)
    {
        if (ReferenceEquals(item.detailOf, item.Detail) && item.detailRoom == room
            && ReferenceEquals(item.detailFont, skin.Font) && item.detailScale == scale && item.detailMarkup == item.DetailMarkup)
        {
            source = item.detailCutLength >= 0 && item.detailPlain is not null ? item.detailPlain : item.Detail;
            return item.detailCutLength;
        }

        int cut = -1;
        string? plain = null;
        string shown = item.Detail;
        if (skin.Font.Measure(shown, scale, item.DetailMarkup).X > room)
        {
            if (skin.Font.Measure(CUT, scale, markup: false).X * 3.0f > room)
            {
                cut = -2;
            }
            else
            {
                plain = item.DetailMarkup ? WithoutIcons(shown) : null;
                cut = CutLength(plain ?? shown, skin, scale, room);
            }
        }

        (item.detailOf, item.detailRoom, item.detailFont, item.detailScale, item.detailMarkup, item.detailPlain, item.detailCutLength) =
            (item.Detail, room, skin.Font, scale, item.DetailMarkup, plain, cut);
        source = cut >= 0 && plain is not null ? plain : shown;
        return cut;
    }

    // A row's detail cut to its room with dots, kept like its text is, nothing when not even the dots fit
    private static string FittedDetail(UITreeItem item, UISkin skin, float scale, float room)
    {
        FittedDetailCutLength(item, skin, scale, room, out _);
        return item.detailFitted;
    }

    // Reusable builder for WithoutIcons so stripping icon tags does not allocate a StringBuilder per call
    [ThreadStatic]
    private static System.Text.StringBuilder? withoutIconsBuilder;

    // Some text with its icons taken out, $(name) and [icon:name] both
    internal static string WithoutIcons(string text)
    {
        if (text.Length == 0 || text.AsSpan().IndexOfAny('[', '$') < 0)
            return text;

        var plain = withoutIconsBuilder ??= new System.Text.StringBuilder(64);
        plain.Clear();
        bool stripped = false;
        for (int i = 0; i < text.Length; i++)
        {
            if (text[i] == '[' && text.AsSpan(i).StartsWith("[icon:") && text.IndexOf(']', i) is var end and > 0)
            {
                i = end;
                stripped = true;
                continue;
            }

            if (text[i] == '$' && text.AsSpan(i).StartsWith("$(") && text.IndexOf(')', i) is var close and > 0)
            {
                i = close;
                stripped = true;
                continue;
            }

            plain.Append(text[i]);
        }

        return stripped ? plain.ToString() : text;
    }

    // Zero-allocation trimmed prefix length that fits before "..." in the given room
    private static int CutLength(ReadOnlySpan<char> text, UISkin skin, float scale, float room)
    {
        float dots = skin.Font.Measure(CUT, scale, markup: false).X;
        int low = 0, high = text.Length;
        while (low < high)
        {
            int middle = (low + high + 1) / 2;
            if (skin.Font.Measure(text[..middle], scale, markup: false).X + dots <= room)
                low = middle;
            else
                high = middle - 1;
        }

        while (low > 0 && char.IsWhiteSpace(text[low - 1]))
            low--;
        return low;
    }

    // As much of some text as fits with dots after it
    private static string Cut(string text, UISkin skin, float scale, float room) =>
        string.Concat(text.AsSpan(0, CutLength(text, skin, scale, room)), CUT);

    /// <summary>
    /// Zero-allocation helper returning the trimmed prefix length (-1 when full text fits) for a row's text,
    /// cached on the item by text reference, room, font, and scale.
    /// </summary>
    private static int FittedCutLength(UITreeItem item, UISkin skin, float scale, float room)
    {
        string text = item.wrapLine ?? item.Text;
        if (ReferenceEquals(item.fittedOf, text) && item.fittedRoom == room
            && ReferenceEquals(item.fittedFont, skin.Font) && item.fittedScale == scale)
            return item.fittedCutLength;

        int cut = -1;
        if (room > 0.0f && skin.Font.Measure(text, scale, markup: false).X > room)
            cut = CutLength(text, skin, scale, room);

        (item.fittedOf, item.fittedRoom, item.fittedFont, item.fittedScale, item.fittedCutLength) = (text, room, skin.Font, scale, cut);
        return cut;
    }

    /// <summary>
    /// Helper method for a row's text as much as fits in so much room, cut with dots at the end, worked out once for the
    /// text, room, font and scale and kept on the row.
    /// </summary>
    private static string Fitted(UITreeItem item, UISkin skin, float scale, float room)
    {
        FittedCutLength(item, skin, scale, room);
        return item.fitted;
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("indent", () => Indent, value => Indent = value);
        Expose("color", () => Color ?? Vector4.Zero, value => Color = value);
        Expose("radius", () => Radius, value => Radius = value);
        Expose("row_height", () => RowHeight, value => RowHeight = value);
        Expose("text_scale", () => TextScale, value => TextScale = value);
        Expose("guides", () => Guides, value => Guides = value);
        Expose("toggle_on_click", () => ToggleOnClick, value => ToggleOnClick = value);
        Expose("takes_keys", () => TakesKeys, value => TakesKeys = value);
    }
}
