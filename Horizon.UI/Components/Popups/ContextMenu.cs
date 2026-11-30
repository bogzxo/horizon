using Horizon.Rendering;
using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// The list that pops up where you right click, with cut, copy, delete, bring to front, that sort of thing. It's the same
/// <see cref="Menu"/> a <see cref="MenuBar"/> opens, so whatever builds one builds the other, icons, menus inside of
/// it and all.
/// <code>
/// row.OnContextMenu = point =>
/// {
///     var menu = new Menu("row");
///     menu.Add("Rename", Rename, "F2", icon: "edit");
///     menu.AddSeparator();
///     menu.Add("Delete", Delete, "Del", icon: "trash");
///     ContextMenu.Show(row.Module!, point, menu);
/// };
/// </code>
/// It sits on top of everything in its module until something is picked, or you click anywhere else. One per module,
/// showing another just swaps what's in it. Nothing about it goes into a layout file.
/// </summary>
public sealed class ContextMenu : UIComponent
{
    private Menu? menu;
    private Vector2 corner;
    private MenuPanel? panel;

    /// <summary>The menu that is showing, null when it's shut.</summary>
    public Menu? Showing => IsPopupOpen ? menu : null;

    /// <summary>The menu open off one of its items (the deepest, when they go further), null for none.</summary>
    public Menu? OpenSubmenu => Panel?.OpenSubmenu;

    /// <summary>How big its text is, 0 for the skin's.</summary>
    public float TextScale { get; set; }

    /// <summary>
    /// Shows a menu with its top left corner at a point of a module, in the module's units (what
    /// <see cref="OnContextMenu"/> hands you). Kept inside the module's frame so it never hangs off the edge.
    /// </summary>
    public static ContextMenu Show(UIModule module, Vector2 point, Menu menu)
    {
        var shown = module.Root.Children.OfType<ContextMenu>().FirstOrDefault() ?? module.AddComponent(new ContextMenu());

        shown.menu = menu;
        shown.corner = point;
        shown.above = false;
        shown.panel = null;
        shown.OpenPopup();
        return shown;
    }

    /// <summary>
    /// Shows a menu over something at the bottom of the window (a status bar item), its list standing on the item's top edge
    /// from the item's left, under the item with no room above it, and kept inside the module's frame whatever happens.
    /// </summary>
    public static ContextMenu ShowAbove(UIModule module, UIRect item, Menu menu)
    {
        ContextMenu shown = Show(module, item.Min, menu);
        shown.corner = item.Min;
        shown.itemTop = item.Max.Y;
        shown.above = true;
        return shown;
    }

    private bool above;
    private float itemTop;

    /// <inheritdoc cref="Show(UIModule, Vector2, Menu)"/>
    /// <param name="world">Where, in the camera's world (what <see cref="UICompositor.ContextRequested"/> hands you).</param>
    public static ContextMenu ShowAt(UIModule module, Vector2 world, Menu menu) => Show(module, module.ToLocal(world), menu);

    /// <summary>Shuts the menu without picking anything.</summary>
    // The list that was showing as it was put away, painted going, see PaintClosing
    private MenuPanel? closingPanel;

    protected internal override void PopupClosed()
    {
        closingPanel = panel ?? closingPanel;
        panel = null;
    }

    protected internal override bool PaintClosing(UIDrawList list, ref float closedAt)
    {
        if (closingPanel is not { } going || !list.BeginExit(ref closedAt, new Vector2(going.Bounds.Min.X, going.Bounds.Max.Y), new Vector2(0.0f, 6.0f)))
        {
            closingPanel = null;
            return false;
        }

        // Nothing under the pointer, it's going
        going.Paint(list, new Vector2(float.NegativeInfinity), Glass ?? Module?.Compositor.PopupGlass);
        list.EndExit();
        return true;
    }

    public void Close()
    {
        closingPanel = panel ?? closingPanel;
        panel = null;
        ClosePopup();
    }

    private UISkin? Skin => Module?.Compositor.Skin;

    private MenuPanel? Panel
    {
        get
        {
            if (Showing is not { } shown || Skin is not { } skin || Module is not { } module)
                return null;

            panel ??= above
                ? new MenuPanel(shown, skin, TextScale, MenuPlacement.Above, new UIRect(corner, new Vector2(corner.X, itemTop)), module.Frame)
                : new MenuPanel(shown, skin, TextScale, MenuPlacement.AtPoint, new UIRect(corner, corner), module.Frame);
            return panel;
        }
    }

    /// <summary>Where the list is, in the module's units.</summary>
    public UIRect ListBounds => Panel?.Bounds ?? default;

    /// <summary>Where an item of the showing menu is, in the module's units.</summary>
    public UIRect ItemBounds(int index) => Skin is { } skin && Panel is { } shown ? shown.ItemBounds(skin, index) : default;

    /// <summary>
    /// Where an item of the showing menu, or of a menu open off it, is by what it says, scrolled into view first unless
    /// <paramref name="reveal"/> says not to (then empty while it is scrolled out of view).
    /// </summary>
    public UIRect ItemBounds(string label, bool reveal = true) => Skin is { } skin && Panel is { } shown ? shown.ItemBounds(skin, label, reveal) : default;

    /// <summary>Opens the menu of one of its items, by what it says, as resting the pointer on it would.</summary>
    public bool OpenSubmenuOf(string label) =>
        Skin is { } skin && Module is { } module && Panel is { } shown && shown.OpenSubmenuOf(skin, module.Frame, label);

    /// <summary>Whether the list is taller than the window and scrolls.</summary>
    public bool ListScrolls => Panel?.Scrolls ?? false;

    /// <summary>Where every list open now is, the menu's and the ones open off it, in the module's units.</summary>
    public IEnumerable<UIRect> OpenListBounds => Panel?.AllBounds() ?? [];

    protected internal override bool PopupContains(Vector2 point) => Panel?.Contains(point) ?? false;

    // An item pressed leaves the keyboard where it was, with whatever the menu was opened over
    protected internal override bool LeavesFocus => true;

    // Up and Down go along it, Right opens the menu off an item and Left shuts it, Enter picks and Escape shuts it
    protected internal override bool TakesPopupKeys => IsPopupOpen;

    /// <summary>The item the keys are on, in the deepest menu open off it, null while the pointer has the say.</summary>
    public MenuItem? KeyedItem => Panel?.KeyedItem;

    protected internal override void OnPopupKeys(Horizon.Input.Keyboard keyboard)
    {
        if (Panel is not { } shown || Skin is not { } skin || Module is not { } module || MenuPanel.Read(keyboard) is not { } read)
            return;

        Vector2 pointer = module.ToLocal(module.Compositor.Pointer.Position);
        switch (shown.Key(skin, module.Frame, pointer, read.Key, read.Letter, out MenuItem? picked))
        {
            case MenuKeyResult.Picked:
                Close();
                picked?.OnPicked?.Invoke();
                break;
            case MenuKeyResult.Close:
                Close();
                break;
        }
    }

    // The wheel scrolls the list under the pointer, one too tall for the window
    protected internal override bool UsesScrollSpeed => true;
    internal override UIRect WheelViewport => ListBounds;
    protected internal override bool OnScroll(float delta) =>
        Skin is { } skin && Module is { } module && Panel is { } shown && shown.Wheel(skin, module.ToLocal(module.Compositor.Pointer.Position), delta);

    protected internal override void PaintPopup(UIDrawList list)
    {
        if (Panel is not { } shown || Module is not { } module)
            return;

        Vector2 pointer = module.ToLocal(module.Compositor.Pointer.Position);
        shown.Track(list.Skin, module.Frame, pointer);
        shown.Paint(list, pointer, Glass ?? module.Compositor.PopupGlass);
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (Panel is not { } shown || Skin is not { } skin)
            return;

        MenuItem? item = shown.Pick(skin, point, out bool inside);

        // A separator, a menu of its own or something that can't be done right now leaves it open
        if (item is null && inside)
            return;

        Close();
        item?.OnPicked?.Invoke();
    }
}
