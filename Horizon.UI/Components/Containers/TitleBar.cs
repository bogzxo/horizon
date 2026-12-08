using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Helper class for the buttons of a window drawn by the UI, the minimise, maximise and close of a <see cref="TitleBar"/>
/// and the close of a <see cref="WindowPanel"/>. A Codicon each, a box behind it under the pointer, red for a close.
/// </summary>
internal static class UIWindowButtons
{
    public static readonly Vector4 CloseRed = new(0.9f, 0.17f, 0.2f, 1.0f);

    /// <param name="corner">How round its top right corner is, the window's own corner when it's the close button in it, 0 for square.</param>
    public static void Paint(UIDrawList list, UIRect area, string icon, bool hovered, bool pressed, bool close, Vector4 color, float corner = 0.0f)
    {
        UISkin skin = list.Skin;
        if (hovered)
        {
            Vector4 fill = close ? CloseRed with { W = pressed ? 0.75f : 1.0f } : pressed ? skin.HoverColor * 1.6f : skin.HoverColor;
            if (corner <= 0.0f)
                list.Rect(area, fill);
            else
                CornerRect(list, area, MathF.Min(corner, MathF.Min(area.Width, area.Height) * 0.5f), fill);
        }

        float side = MathF.Round(MathF.Min(area.Height, area.Width) * 0.42f);
        Vector2 middle = Vector2.Round(area.Center);
        list.Symbol(icon, new UIRect(middle - new Vector2(side * 0.5f), middle + new Vector2(side * 0.5f)), hovered && close ? Vector4.One : color);
    }

    // A box with only its top right corner rounded, in three pieces that don't overlap, so one that's partly see through
    // (a close button held down) has no darker seams. The red of a close in the corner of a round window was a square
    // stuck out past the curve of the window
    private static void CornerRect(UIDrawList list, UIRect area, float radius, Vector4 fill)
    {
        Vector2 bend = new(area.Max.X - radius, area.Max.Y - radius);
        list.Rect(new UIRect(area.Min, new Vector2(bend.X, area.Max.Y)), fill);
        list.Rect(new UIRect(new Vector2(bend.X, area.Min.Y), new Vector2(area.Max.X, bend.Y)), fill);

        list.PushClip(new UIRect(bend, area.Max));
        list.RoundRect(new UIRect(bend - new Vector2(radius), area.Max), radius, fill);
        list.PopClip();
    }
}

/// <summary>
/// The title bar of a window that has none of the system's (<c>WindowManagerConfiguration.CustomFrame</c>), drawn by the
/// UI in its skin. The window's icon and title, its minimise, maximise and close at the right end, and whatever a layout
/// puts in it in between (a menu bar, VS Code's way). Dragging it anywhere nothing else takes the press moves the window,
/// a double click maximises it or brings it back. It works on a window with the system's frame as well, for a
/// fullscreen game that wants a bar of its own.
/// <code>
/// let bar = compositor.title_bar({ title: "Hex", icon: "layout" });
/// let menu = compositor.menu_bar({ parent: bar });
/// </code>
/// </summary>
public class TitleBar : StackPanel
{
    private const float BUTTON_WIDTH = 46.0f;
    private const double DOUBLE_CLICK = 0.4;

    private enum Part { None, Bar, Proxy, Minimize, Maximize, Close }
    private Part pressedPart;
    private double lastPress = -1.0;
    private Vector2 proxyPressPoint;
    private bool draggingProxy;
    private Action<Vector2>? onProxyMenu;
    private Action<Vector2>? defaultContextMenu;
    private Menu? tileMenu;

    /// <summary>What it says, the window's own title when it is left empty.</summary>
    public string Title { get; set; } = string.Empty;

    /// <summary>An icon drawn before the title representing the active document, empty for none.</summary>
    public string ProxyIcon { get; set; } = string.Empty;

    /// <summary>The colour of <see cref="ProxyIcon"/>, or null to use the skin's dim text colour.</summary>
    public Vector4? ProxyIconColor { get; set; }

    /// <summary>The file path represented by the document proxy icon, passed to drag and drop callbacks.</summary>
    public string? ProxyPath { get; set; }

    /// <summary>Alias for <see cref="ProxyPath"/>: the file path represented by the document proxy icon.</summary>
    public string? RepresentedFile
    {
        get => ProxyPath;
        set => ProxyPath = value;
    }

    /// <summary>Whether the active document has unsaved modifications.</summary>
    public bool DocumentModified { get; set; }

    /// <summary>Called with the pointer position when the user opens the proxy path menu.</summary>
    public Action<Vector2>? OnProxyMenu
    {
        get => onProxyMenu;
        set
        {
            onProxyMenu = value;
            if (value is not null && OnContextMenu is null)
            {
                defaultContextMenu ??= HandleContextMenu;
                OnContextMenu = defaultContextMenu;
            }
        }
    }

    /// <summary>
    /// Called when the user picks a tiling region from the maximize button's context menu. When null, tiles the active
    /// window via <see cref="Horizon.Core.WindowManager.TileWindow"/> with haptic feedback.
    /// </summary>
    public Action<Horizon.Platform.WindowTileKind>? OnTile { get; set; }

    /// <summary>Called while dragging the document proxy icon, with <see cref="ProxyPath"/> and pointer position.</summary>
    public Action<string, Vector2>? OnProxyDrag { get; set; }

    /// <summary>Called when a proxy icon drag is released, with <see cref="ProxyPath"/> and pointer position.</summary>
    public Action<string, Vector2>? OnProxyDrop { get; set; }

    /// <summary>Called when an in-progress proxy icon drag is cancelled.</summary>
    public Action? OnProxyDragCancel { get; set; }

    /// <summary>Optional centred accessory control in the title bar; the title stays clear of it while visible.</summary>
    public UIComponent? CenterAccessory { get; set; }

    /// <summary>The interactive hit area of the document proxy icon from the last paint, or empty when none is shown.</summary>
    public UIRect ProxyBounds { get; private set; }

    // Bounding box of the painted proxy + title + caption block from the last paint, used for context menu hit testing and layout tests.
    internal UIRect TitlePaintedBounds { get; private set; }

    private bool HasProxyInteraction => onProxyMenu is not null || OnProxyDrop is not null || OnProxyDrag is not null
        || (ProxyPath is { Length: > 0 } && Horizon.Platform.PlatformMacServices.IsSupported);

    protected internal override bool LeavesFocus => true;

    /// <summary>Opens the window tiling context menu anchored at <paramref name="at"/>, or below the maximize button when omitted.</summary>
    public void ShowTileMenu(Vector2? at = null)
    {
        if (Module is not { } module)
            return;

        Vector2 anchor = at ?? (ShowsWindowButtons
            ? new Vector2(ButtonBounds(1).Min.X, ButtonBounds(1).Min.Y)
            : new Vector2(Bounds.Max.X - ButtonWidth * 2.0f, Bounds.Min.Y));

        ContextMenu.Show(module, anchor, GetOrCreateTileMenu());
    }

    private Menu GetOrCreateTileMenu()
    {
        if (tileMenu is not null)
            return tileMenu;

        var menu = new Menu("Window Tiling");
        menu.Add("Tile Window Left", () => RequestTile(Horizon.Platform.WindowTileKind.LeftHalf));
        menu.Add("Tile Window Right", () => RequestTile(Horizon.Platform.WindowTileKind.RightHalf));
        menu.Add("Tile Window Top", () => RequestTile(Horizon.Platform.WindowTileKind.TopHalf));
        menu.Add("Tile Window Bottom", () => RequestTile(Horizon.Platform.WindowTileKind.BottomHalf));
        menu.AddSeparator();
        menu.Add("Center Window", () => RequestTile(Horizon.Platform.WindowTileKind.CenterStage));
        menu.Add("Fill Working Area", () => RequestTile(Horizon.Platform.WindowTileKind.Fill));
        return tileMenu = menu;
    }

    private void RequestTile(Horizon.Platform.WindowTileKind kind)
    {
        if (OnTile is { } custom)
            custom(kind);
        else
            DefaultTile(kind);
    }

    private static void DefaultTile(Horizon.Platform.WindowTileKind kind)
    {
        GameEngine.Instance?.WindowManager?.TileWindow(kind);
        Horizon.Platform.PlatformHaptics.Perform(Horizon.Platform.HapticPattern.Generic);
    }

    private void HandleContextMenu(Vector2 point)
    {
        if (ShowsWindowButtons && ButtonBounds(1).Contains(point))
        {
            ShowTileMenu(point);
            return;
        }

        if (onProxyMenu is null)
            return;

        if ((!ProxyBounds.IsEmpty && ProxyBounds.Contains(point))
            || (!TitlePaintedBounds.IsEmpty && TitlePaintedBounds.Contains(point)))
        {
            onProxyMenu(point);
        }
    }

    /// <summary>
    /// What is written after the title, smaller and quieter: the name of the program whose window this is, where the
    /// title is what's open in it ("Program.cs" and then "Hex3"). Empty for none. It gives way first when room is short,
    /// the title is what somebody is looking for.
    /// </summary>
    public string Caption { get; set; } = string.Empty;

    // How much smaller than the title its caption is written, and the gap between the two
    private const float CAPTION_SCALE = 0.86f, CAPTION_GAP = 10.0f;

    // The least room a caption is cut down to fit, in less it isn't written at all. At 48 a narrow window's caption was
    // its first two letters and an ellipsis, which said nothing
    private const float CAPTION_LEAST = 120.0f;

    private (string Text, UIFont? Font, float Scale, float Room) captionFitFor;
    private string fittedCaption = string.Empty;

    // The caption cut to the room it has, kept for as long as nothing about it changes like the title's
    private string FitCaption(string caption, UIFont font, float scale, float room)
    {
        var key = (caption, font, scale, room);
        if (captionFitFor == key)
            return fittedCaption;
        captionFitFor = key;
        float dots = font.Measure("…", scale, markup: false).X;
        int length = caption.Length;
        while (length > 0 && font.Measure(caption.AsSpan(0, length), scale, markup: false).X > room - dots)
            length--;
        if (length > 0 && char.IsHighSurrogate(caption[length - 1]))
            length--;
        return fittedCaption = length > 0 ? caption[..length].TrimEnd() + "…" : string.Empty;
    }
    private (string Text, UIFont? Font, float Scale, float Room) titleFitFor;
    private string fittedTitle = string.Empty;

    private string FitTitle(string title, UIFont font, float scale, float room)
    {
        var key = (title, font, scale, room);
        if (titleFitFor == key)
            return fittedTitle;
        titleFitFor = key;
        if (font.Measure(title, scale, markup: false).X <= room)
            return fittedTitle = title;
        float dots = font.Measure("…", scale, markup: false).X;
        if (room <= dots)
            return fittedTitle = string.Empty;
        int length = title.Length;
        while (length > 0 && font.Measure(title.AsSpan(0, length), scale, markup: false).X > room - dots)
            length--;
        if (length > 0 && char.IsHighSurrogate(title[length - 1]))
            length--;
        return fittedTitle = title[..length] + "…";
    }

    /// <summary>One of the icons every skin has (<see cref="UISymbols"/>) at the left end, empty for none.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>An image used instead of the symbol, tinted with <see cref="IconColor"/> or the skin's accent.</summary>
    public string IconFile { get; set; } = string.Empty;

    /// <summary>The colour of the icon, null for the skin's accent.</summary>
    public Vector4? IconColor { get; set; }

    /// <summary>Whether it has the window's minimise, maximise and close at the right end.</summary>
    public bool WindowButtons { get; set; } = true;

    // Only where there's a window to minimise and maximise, a phone's bar has no business pretending, and not where the
    // system draws them itself (a Mac's traffic lights). Without an engine (a test laying the bar out) it's what it was told
    private bool ShowsWindowButtons => WindowButtons &&
        (GameEngine.Instance?.WindowManager is not { } window || ((window.Features & Horizon.Platform.PlatformFeatures.Window) != 0 && !window.NativeChrome));

    /// <summary>
    /// How much room to leave empty at the left end, in the window's pixels, on top of what the system's own frame controls
    /// cover (a Mac's traffic lights, see <see cref="Horizon.Core.WindowManager.FrameInsets"/>, which is 0 in fullscreen).
    /// </summary>
    public float LeadingInset { get; set; }

    // The room at the left end that the window's frame controls and LeadingInset take, in the UI's units
    private float LeadingRoom
    {
        get
        {
            float pixels = LeadingInset + (GameEngine.Instance?.WindowManager?.FrameInsets.Leading ?? 0.0f);
            return LeadingRoomFor(pixels, Module?.Compositor.UIScale ?? 1.0f);
        }
    }

    /// <summary>The room at the left end the window's pixels take, in the UI's units, where a unit is <paramref name="uiScale"/> pixels.</summary>
    public static float LeadingRoomFor(float pixels, float uiScale) => pixels > 0.0f && uiScale > 0.0f ? pixels / uiScale : 0.0f;

    private float reportedBar = -1.0f;

    /// <summary>How tall it is when nothing in it is taller, in the window's pixels (see <see cref="PixelSized"/>).</summary>
    public float Height { get; set; } = 32.0f;

    /// <summary>
    /// Whether its height, its title and its buttons are in the window's pixels rather than the UI's units, so a UI that
    /// is drawn bigger (a bigger screen, <see cref="UICompositor.Scale"/>) doesn't have a title bar that grows with it, the
    /// system's never does. On a screen the system scales (<see cref="UICompositor.DisplayScale"/>) they're that much
    /// bigger, the same as the system's own title bars there. What is put in it is the program's to size.
    /// <para>
    /// The one thing of a UI that stays out of its interface size, which is what a game's player expects of a window's
    /// frame. A program whose title bar is its own menus (an editor's) switches it off, or its menus are the only words
    /// that don't grow when the person asks for everything bigger.
    /// </para>
    /// </summary>
    public bool PixelSized { get; set; } = true;

    // A window's pixel in the UI's units, times the scale of the screen it's on when the window follows that
    private float Unit
    {
        get
        {
            if (!PixelSized || Module is not { } module)
                return 1.0f;

            UICompositor compositor = module.Compositor;
            float uiScale = module.UnitScale > 0.0f ? module.UnitScale : compositor.UIScale;
            float displayScale = compositor.DesignSize is null && module.DesignSize is null
                ? compositor.DisplayScale
                : GameEngine.Instance?.WindowManager is { ScalesToDisplay: true } scaled
                    ? scaled.DisplayScale
                    : 1.0f;
            return UnitFor(true, uiScale, displayScale);
        }
    }

    /// <summary>
    /// Helper method to compute how many UI layout units equal one display-scaled window pixel for a title bar.
    /// Accounts for HiDPI <c>ScaleToDisplay</c>, <see cref="UICompositor.DesignSize"/>, and <see cref="UICompositor.Scale"/>.
    /// </summary>
    internal static float UnitFor(bool pixelSized, float uiScale, float displayScale)
    {
        if (!pixelSized || uiScale <= 0.0f)
            return 1.0f;

        float density = displayScale > 0.0f ? displayScale : 1.0f;
        return density / uiScale;
    }

    /// <summary>
    /// How round the window's top right corner is, in the window's pixels, for the close button in it to be the same shape
    /// under the pointer. Windows 11 rounds a window by 8 pixels, nothing else rounds one the UI hasn't drawn round.
    /// </summary>
    public float WindowCorner { get; set; } = OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22000) ? 8.0f : 0.0f;

    /// <summary>Custom caption decoration. A null value keeps the usual title bar and its button metrics.</summary>
    public UITitleBarLook? CaptionLook { get; set; }

    /// <summary>Whether to use the caption decoration's inactive paint.</summary>
    public bool CaptionInactive { get; set; }

    // At least as tall as the system's own title bar where it draws the window's frame controls, they are centred in it
    // (exactly as tall where the system says so, a Mac's full screen, whose own bar slides down over this one)
    private float BarHeight
    {
        get
        {
            var insets = GameEngine.Instance?.WindowManager?.FrameInsets ?? default;
            float system = LeadingRoomFor(insets.Height, Module?.Compositor.UIScale ?? 1.0f);
            return insets.Exact && system > 0.0f ? system : MathF.Max((CaptionLook?.Height ?? Height) * Unit, system);
        }
    }
    private float ButtonWidth => BUTTON_WIDTH * Unit;

    /// <summary>The scale of the title, or zero for a little smaller than the skin's.</summary>
    public float TextScale { get; set; }

    /// <summary>
    /// What the close does, null for asking the window to close (which a program can say no to, see
    /// <c>WindowManager.CloseRequested</c>).
    /// </summary>
    public Action? OnClose { get; set; }

    public TitleBar()
    {
        Direction = UIDirection.Horizontal;
        Fill = UIFill.Horizontal;
        defaultContextMenu = HandleContextMenu;
        OnContextMenu = defaultContextMenu;
    }

    protected override bool HitTestVisible => true;

    private float ScaleOf(UISkin skin) => (TextScale > 0.0f ? TextScale : skin.TextScale) * Unit;

    // The room at the left for the icon, and at the right for the buttons
    private float IconRoom => (ShowsIcon ? BarHeight : 0.0f) + LeadingRoom;

    // Not in the system's full screen on a Mac, where the traffic lights come down over the bar's left end
    private bool ShowsIcon => (Icon.Length > 0 || IconFile.Length > 0) &&
        !(GameEngine.Instance?.WindowManager is { NativeChrome: true } window && window.FrameInsets.Height <= 0.0f);
    private float ButtonsRoom => (ShowsWindowButtons ? CaptionClusterWidth : 0.0f) + TrailingRoom;

    private float CaptionClusterWidth => CaptionLook is { } look
        ? (look.Buttons.X + look.Buttons.Y + look.Buttons.Z + (Maximized ? 0.0f : look.EndInset)) * Unit
        : ButtonWidth * 3.0f;

    // The room the window's rounded corner takes at the right end, where the system draws the frame controls at the left
    private float TrailingRoom => LeadingRoomFor(GameEngine.Instance?.WindowManager?.FrameInsets.Trailing ?? 0.0f, Module?.Compositor.UIScale ?? 1.0f);

    protected override Vector2 Measure(UISkin skin)
    {
        Vector2 inside = base.Measure(skin);
        return new Vector2(inside.X + IconRoom + ButtonsRoom, MathF.Max(inside.Y, BarHeight));
    }

    protected override void Arrange(UIRect content)
    {
        var inside = new UIRect(new Vector2(content.Min.X + IconRoom, content.Min.Y), new Vector2(content.Max.X - ButtonsRoom, content.Max.Y));
        float gap = Spacing >= 0 ? Spacing : Module?.Compositor.Skin?.Spacing ?? 0;
        UIComponent? centerAccessory = CenterAccessory is { Visible: true } visibleAccessory ? visibleAccessory : null;

        // Lay out left-side children in stack order, keeping right-anchored children and CenterAccessory separate.
        float cursor = inside.Min.X;
        for (int i = 0; i < ChildSpan.Length; i++)
        {
            var child = ChildSpan[i];
            if (!child.Visible || ReferenceEquals(child, centerAccessory) || child.Anchor.ToVector().X > 0)
                continue;

            Vector2 size = child.DesiredSize;
            Vector2 side = child.Anchor.ToVector();
            if (Stretch || (child.Fill & UIFill.Vertical) != 0)
            {
                size.Y = inside.Height;
                side.Y = 0.0f;
            }

            float centerY = inside.Center.Y + side.Y * (inside.Height - size.Y);
            child.ArrangeTree(UIRect.FromCenter(new Vector2(cursor + size.X * 0.5f, centerY), size));
            cursor += size.X + gap;
        }

        // Right-anchored accessories live beside the window controls, independently of the menus on the left.
        float right = inside.Max.X;
        for (int i = ChildSpan.Length - 1; i >= 0; i--)
        {
            var child = ChildSpan[i];
            if (!child.Visible || ReferenceEquals(child, centerAccessory) || child.Anchor.ToVector().X <= 0)
                continue;

            var size = child.DesiredSize;
            child.ArrangeTree(UIRect.FromCenter(new Vector2(right - size.X * 0.5f, inside.Center.Y), size));
            right -= size.X + gap;
        }

        // Place the optional CenterAccessory horizontally centred in the bar while staying inside the available span.
        float menuRight = right;
        if (centerAccessory is not null && ReferenceEquals(centerAccessory.Parent, this))
        {
            Vector2 size = centerAccessory.DesiredSize;
            if (Stretch || (centerAccessory.Fill & UIFill.Vertical) != 0)
                size.Y = inside.Height;

            float minCenter = inside.Min.X + size.X * 0.5f;
            float maxCenter = MathF.Max(minCenter, right - size.X * 0.5f);
            float centerX = Math.Clamp(Bounds.Center.X, minCenter, maxCenter);
            centerAccessory.ArrangeTree(UIRect.FromCenter(new Vector2(centerX, inside.Center.Y), size));
            menuRight = MathF.Min(menuRight, centerAccessory.Bounds.Min.X - gap);
        }

        // The menus have what's left before those, the ones that don't fit go into the bar's last menu. They were laid
        // out as wide as all of them and ran under the buttons at the right end at 200%
        if (Module?.Compositor.Skin is not { } skin)
            return;

        for (int i = 0; i < ChildSpan.Length; i++)
        {
            if (ChildSpan[i] is not MenuBar { Visible: true } bar || ReferenceEquals(bar, centerAccessory) || bar.Anchor.ToVector().X > 0)
                continue;

            UIRect at = bar.Bounds;
            bar.Room = MathF.Max(1.0f, MathF.Floor(menuRight - at.Min.X));
            float width = MathF.Min(bar.ShownWidth(skin), bar.Room);
            if (MathF.Abs(width - at.Width) > 0.5f)
                bar.ArrangeTree(new UIRect(at.Min, new Vector2(at.Min.X + width, at.Max.Y)));
        }
    }

    /// <summary>The trailing edge for title-bar children, before the window buttons or native frame inset.</summary>
    public float ContentRight => Bounds.Shrink(Padding).Max.X - ButtonsRoom;

    /// <summary>Where one of the window's buttons is, in the module's units.</summary>
    public UIRect ButtonBounds(int index)
    {
        if (CaptionLook is { } look)
        {
            float unit = Unit;
            float width = index switch { 0 => look.Buttons.X, 1 => look.Buttons.Y, _ => look.Buttons.Z };
            float after = index switch { 0 => look.Buttons.Y + look.Buttons.Z, 1 => look.Buttons.Z, _ => 0.0f };
            float end = Bounds.Max.X - (after + (Maximized ? 0.0f : look.EndInset)) * unit;
            float bottom = MathF.Max(Bounds.Min.Y, Bounds.Max.Y - look.ButtonHeight * unit);
            return new UIRect(new Vector2(end - width * unit, bottom), new Vector2(end, Bounds.Max.Y));
        }

        float right = Bounds.Max.X - (2 - index) * ButtonWidth;
        return new UIRect(new Vector2(right - ButtonWidth, Bounds.Min.Y), new Vector2(right, Bounds.Max.Y));
    }

    private Part PartAt(Vector2 point)
    {
        if (!Bounds.Contains(point))
            return Part.None;

        if (ShowsWindowButtons)
        {
            if (ButtonBounds(0).Contains(point)) return Part.Minimize;
            if (ButtonBounds(1).Contains(point)) return Part.Maximize;
            if (ButtonBounds(2).Contains(point)) return Part.Close;
        }

        if (!ProxyBounds.IsEmpty && ProxyBounds.Contains(point) && HasProxyInteraction)
            return Part.Proxy;

        return Part.Bar;
    }

    private Vector2 Pointer => Module is { } module ? module.ToLocal(module.Compositor.Pointer.Position) : default;

    private static bool Maximized => GameEngine.Instance?.WindowManager?.IsMaximized ?? false;

    private bool IsProxyAreaHovered(Vector2 pointer) =>
        IsHovered && ((!ProxyBounds.IsEmpty && ProxyBounds.Contains(pointer))
            || (!TitlePaintedBounds.IsEmpty && TitlePaintedBounds.Contains(pointer)));

    protected override long PaintVersion
    {
        get
        {
            Vector2 pointer = Pointer;
            int hoveredButton = -1;
            if (IsHovered && ShowsWindowButtons)
            {
                for (int i = 0; i < 3; i++)
                {
                    if (ButtonBounds(i).Contains(pointer))
                    {
                        hoveredButton = i;
                        break;
                    }
                }
            }

            var hash = new HashCode();
            hash.Add(Bounds);
            hash.Add(Color);
            hash.Add(Title);
            hash.Add(Caption);
            hash.Add(Icon);
            hash.Add(IconFile);
            hash.Add(IconColor);
            hash.Add(ProxyIcon);
            hash.Add(ProxyIconColor);
            hash.Add(DocumentModified);
            hash.Add(HasProxyInteraction);
            hash.Add(draggingProxy);
            hash.Add(IsProxyAreaHovered(pointer));
            hash.Add(ShowsWindowButtons);
            hash.Add(hoveredButton);
            hash.Add(IsPressed);
            hash.Add(Maximized);
            hash.Add(Height);
            hash.Add(PixelSized);
            hash.Add(TextScale);
            hash.Add(LeadingInset);
            hash.Add(WindowCorner);
            if (CaptionLook is { } look)
            {
                hash.Add(look);
                hash.Add(CaptionInactive);
            }
            hash.Add(CenterAccessory?.Visible ?? false);
            if (CenterAccessory is { Visible: true } accessory)
                hash.Add(accessory.Bounds);
            return hash.ToHashCode() & 0x7FFFFFFF;
        }
    }

    private void PaintCaptionText(UIDrawList list, string text, UIRect area, float scale, Vector4 fallback)
    {
        if (CaptionLook is not { } decoration)
        {
            list.Text(text, area, Origin.Left, scale, fallback, markup: false);
            return;
        }

        // Draw only around the glyph run. The faint outer samples feather into glass without a label plate.
        if (decoration.Halo > 0.0f)
        {
            float reach = decoration.Halo * Unit;
            ReadOnlySpan<Vector2> directions =
            [
                new(1, 0), new(-1, 0), new(0, 1), new(0, -1),
                new(0.7071f, 0.7071f), new(-0.7071f, 0.7071f), new(0.7071f, -0.7071f), new(-0.7071f, -0.7071f)
            ];
            ReadOnlySpan<float> rings = [0.014f, 0.032f, 0.075f, 0.33f];
            for (int ring = 0; ring < rings.Length; ring++)
            {
                float spread = reach * (rings.Length - ring) / rings.Length;
                Vector4 halo = new(1, 1, 1, rings[ring]);
                foreach (Vector2 direction in directions)
                {
                    Vector2 offset = direction * spread;
                    list.Text(text, new UIRect(area.Min + offset, area.Max + offset), Origin.Left, scale, halo, markup: false);
                }
            }
            list.Text(text, area, Origin.Left, scale, new Vector4(1, 1, 1, 0.90f), markup: false);
        }

        list.Text(text, area, Origin.Left, scale, decoration.Ink, markup: false);
    }

    private bool PaintCaptionButton(UIDrawList list, UIRect area, UITitleBarLook look, int button, bool over, bool pressed)
    {
        bool close = button == 2;
        string role = close ? look.CloseRole : look.ButtonRole;
        UISurfaceState state = CaptionInactive ? UISurfaceState.Inactive : pressed ? UISurfaceState.Pressed
            : over ? UISurfaceState.Hover : UISurfaceState.Normal;
        if (list.Skin.SurfaceStyles?.TryGet(role, state, out _) != true)
            return false;

        float unit = Unit;
        if (!CaptionInactive && over)
        {
            Vector4 glow = close ? new(1.0f, 0.28f, 0.12f, 0.66f) : new(0.13f, 0.71f, 1.0f, 0.62f);
            list.Shadow(area.Shrink(new UIEdges(unit)), 2.0f * unit, 5.0f * unit, glow);
        }

        list.Surface(role, state, area);
        Vector2 middle = Vector2.Round(area.Center);
        Vector4 edge = new(0.10f, 0.17f, 0.23f, CaptionInactive ? 0.52f : 0.95f);
        Vector4 ink = new(1.0f, 1.0f, 1.0f, CaptionInactive ? 0.63f : 1.0f);
        switch (button)
        {
            case 0:
                middle.Y -= 2.0f * unit;
                list.Rect(UIRect.FromCenter(middle, new Vector2(9.0f, 3.0f) * unit), edge);
                list.Rect(UIRect.FromCenter(middle, new Vector2(7.0f, 1.0f) * unit), ink);
                break;
            case 1 when Maximized:
                UIRect rear = UIRect.FromCenter(middle + new Vector2(1.0f, 1.0f) * unit, new Vector2(7.0f) * unit);
                list.Outline(rear, 2.0f * unit, edge);
                list.Outline(rear.Shrink(new UIEdges(0.5f * unit)), unit, ink);
                UIRect front = UIRect.FromCenter(middle - new Vector2(1.5f, 1.5f) * unit, new Vector2(7.0f) * unit);
                list.Rect(front, edge);
                list.Outline(front.Shrink(new UIEdges(1.0f * unit)), unit, ink);
                break;
            case 1:
                UIRect square = UIRect.FromCenter(middle, new Vector2(9.0f, 8.0f) * unit);
                list.Outline(square, 2.5f * unit, edge);
                list.Outline(square.Shrink(new UIEdges(0.75f * unit)), unit, ink);
                break;
            default:
                UIRect stroke = UIRect.FromCenter(middle, new Vector2(3.0f, 8.0f) * unit);
                list.SlantedRect(stroke, 1.0f, edge);
                list.SlantedRect(stroke, -1.0f, edge);
                stroke = UIRect.FromCenter(middle, new Vector2(1.5f, 7.0f) * unit);
                list.SlantedRect(stroke, 1.0f, ink);
                list.SlantedRect(stroke, -1.0f, ink);
                break;
        }
        return true;
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        float scale = ScaleOf(skin);
        Vector2 pointer = Pointer;

        // The system's frame controls are centred in the bar, which they are told the height of (in the window's pixels)
        if (Visible && GameEngine.Instance?.WindowManager is { NativeChrome: true } native && Module is { } own)
        {
            float pixels = Bounds.Height * own.Compositor.UIScale;
            if (MathF.Abs(pixels - reportedBar) > 0.5f)
            {
                reportedBar = pixels;
                native.SetTitleBarHeight(pixels);
            }
        }

        list.BeginPart(-1);
        Vector4 defaultBar = ResolveSurfaceContext(skin).Translucent ? skin.PanelColor : skin.PanelColor with { W = 1.0f };
        list.Rect(Bounds, Color ?? defaultBar);

        if (ShowsIcon)
        {
            float side = MathF.Round(BarHeight * 0.5f);
            Vector2 middle = Vector2.Round(new Vector2(Bounds.Min.X + LeadingRoom + BarHeight * 0.5f, Bounds.Center.Y));
            var area = new UIRect(middle - new Vector2(side * 0.5f), middle + new Vector2(side * 0.5f));
            Vector4 tint = IconColor ?? skin.AccentColor;
            if (IconFile.Length > 0)
            {
                // A title-bar image is small even on a high-DPI screen; keep large source art out of the UI atlas.
                if (skin.TryGetImage(IconFile, 128, out var image)) list.NineSlice(image, area, tint);
            }
            else list.Symbol(Icon, area, tint);
        }

        // The title in the middle of the window, or after what is in the bar when that runs past where the middle would put it
        list.BeginPart(-2);
        ProxyBounds = default;
        TitlePaintedBounds = default;
        string title = Title.Length > 0 ? Resolve(Title) : GameEngine.Instance?.WindowManager?.Title ?? string.Empty;
        if (title.Length > 0)
        {
            float contentEnd = Bounds.Min.X + IconRoom;
            float titleEnd = Bounds.Max.X - ButtonsRoom;
            UIComponent? centerAccessory = CenterAccessory is { Visible: true } visibleAccessory ? visibleAccessory : null;

            foreach (UIComponent child in ChildSpan)
            {
                if (!child.Visible)
                    continue;

                if (ReferenceEquals(child, centerAccessory))
                    titleEnd = MathF.Min(titleEnd, child.Bounds.Min.X - 12.0f * Unit);
                else if (child.Anchor.ToVector().X > 0)
                    titleEnd = MathF.Min(titleEnd, child.Bounds.Min.X - 16.0f * Unit);
                else
                    contentEnd = MathF.Max(contentEnd, child.Bounds.Max.X);
            }

            if (centerAccessory is not null && !ReferenceEquals(centerAccessory.Parent, this) && !centerAccessory.Bounds.IsEmpty)
                titleEnd = MathF.Min(titleEnd, centerAccessory.Bounds.Min.X - 12.0f * Unit);

            float start = contentEnd + 16.0f * Unit;
            float room = MathF.Max(0.0f, titleEnd - start);

            bool hasProxy = ProxyIcon.Length > 0;
            float proxySide = hasProxy ? MathF.Round(BarHeight * 0.48f) : 0.0f;
            float proxyGap = hasProxy ? 6.0f * Unit : 0.0f;
            float proxyReserve = hasProxy ? proxySide + proxyGap : 0.0f;

            // Reserve space for a crisp 5px accent modified dot after the title when the document has unsaved edits.
            float dotSize = 5.0f * Unit;
            float dotGap = 5.0f * Unit;
            float dotReserve = DocumentModified ? dotGap + dotSize : 0.0f;

            // The caption after it, when the two fit whole. The pair is centred as one, so the title sits a little left
            // of the middle and reads as the first of two things and not as a title with something stuck to it
            string caption = Caption.Length > 0 ? Resolve(Caption) : string.Empty;
            float captionScale = scale * CAPTION_SCALE, gap = CAPTION_GAP * Unit;
            Vector2 captionSize = caption.Length > 0 ? skin.Font.Measure(caption, captionScale, markup: false) : Vector2.Zero;

            // The title has the room first (after any proxy icon). The caption gets what's left and is cut short with
            // dots when that isn't all of it (a long note after the program's name), and goes altogether when there's hardly any
            float titleRoom = MathF.Max(0.0f, room - proxyReserve - dotReserve);
            string shown = FitTitle(title, skin.Font, scale, titleRoom);
            Vector2 size = shown.Length > 0 ? skin.Font.Measure(shown, scale, markup: false) : Vector2.Zero;
            bool showProxy = hasProxy && shown.Length > 0;
            if (!showProxy)
                proxyReserve = 0.0f;
            bool showModifiedDot = DocumentModified && shown.Length > 0;
            if (!showModifiedDot)
                dotReserve = 0.0f;

            float captionRoom = room - proxyReserve - size.X - dotReserve - gap;
            if (caption.Length > 0 && captionSize.X > captionRoom)
            {
                caption = captionRoom >= CAPTION_LEAST * Unit ? FitCaption(caption, skin.Font, captionScale, captionRoom) : string.Empty;
                captionSize = caption.Length > 0 ? skin.Font.Measure(caption, captionScale, markup: false) : Vector2.Zero;
            }

            bool captioned = caption.Length > 0 && shown.Length > 0;
            float whole = proxyReserve + size.X + dotReserve + (captioned ? gap + captionSize.X : 0.0f);
            float left = CaptionLook is null ? MathF.Max(start, MathF.Min(Bounds.Center.X - whole * 0.5f, titleEnd - whole)) : start;

            if (shown.Length > 0)
            {
                TitlePaintedBounds = new UIRect(new Vector2(left, Bounds.Min.Y), new Vector2(left + whole, Bounds.Max.Y));
                if (showProxy)
                {
                    ProxyBounds = new UIRect(
                        new Vector2(left - 3.0f * Unit, Bounds.Min.Y + 2.0f * Unit),
                        new Vector2(left + proxySide + 3.0f * Unit, Bounds.Max.Y - 2.0f * Unit));
                }

                // Draw a subtle interactive capsule pill behind the proxy + title block when hovered or dragging the proxy.
                if (HasProxyInteraction && (draggingProxy || IsProxyAreaHovered(pointer)))
                {
                    float contentHeight = MathF.Max(size.Y, showProxy ? proxySide : 0.0f);
                    UIRect contentBox = new(
                        new Vector2(TitlePaintedBounds.Min.X, MathF.Round(Bounds.Center.Y - contentHeight * 0.5f)),
                        new Vector2(TitlePaintedBounds.Max.X, MathF.Round(Bounds.Center.Y + contentHeight * 0.5f)));
                    UIRect capsule = contentBox
                        .Grow(new UIEdges(8.0f * Unit, 3.0f * Unit))
                        .Intersect(Bounds.Shrink(new UIEdges(0.0f, 2.0f * Unit)));
                    if (!capsule.IsEmpty)
                        list.RoundRect(capsule, capsule.Height * 0.5f, skin.HoverColor);
                }
            }

            if (showProxy)
            {
                float iconTop = MathF.Round(Bounds.Center.Y - proxySide * 0.5f);
                var iconArea = new UIRect(new Vector2(left, iconTop), new Vector2(left + proxySide, iconTop + proxySide));

                if (!HasProxyInteraction && IsHovered && ProxyBounds.Contains(pointer))
                    list.Box(ProxyBounds, skin.HoverColor);

                Vector4 iconColor = ProxyIconColor ?? skin.DimTextColor;
                if (DocumentModified)
                    iconColor = iconColor with { W = iconColor.W * 0.55f };
                list.Symbol(ProxyIcon, iconArea, iconColor);
            }

            float textLeft = left + proxyReserve;
            if (shown.Length > 0)
            {
                PaintCaptionText(list, shown, new UIRect(new Vector2(textLeft, Bounds.Min.Y), new Vector2(textLeft + size.X, Bounds.Max.Y)),
                    scale, skin.TextColor * new Vector4(1, 1, 1, 0.8f));
                if (showModifiedDot)
                {
                    float dotCenterX = textLeft + size.X + dotGap + dotSize * 0.5f;
                    list.RoundRect(UIRect.FromCenter(new Vector2(dotCenterX, Bounds.Center.Y), new Vector2(dotSize)), dotSize * 0.5f, skin.AccentColor);
                }
            }
            if (captioned)
            {
                float at = textLeft + size.X + dotReserve + gap;
                PaintCaptionText(list, caption, new UIRect(new Vector2(at, Bounds.Min.Y), new Vector2(at + captionSize.X, Bounds.Max.Y)),
                    captionScale, skin.Palette.DimText);
            }
        }

        if (ShowsWindowButtons)
        {
            bool down = IsPressed;
            for (int i = 0; i < 3; i++)
            {
                list.BeginPart(i);
                UIRect area = ButtonBounds(i);
                bool over = IsHovered && area.Contains(pointer);
                string icon = i switch { 0 => "chrome-minimize", 1 => Maximized ? "chrome-restore" : "chrome-maximize", _ => "chrome-close" };
                if (CaptionLook is not { } decoration || !PaintCaptionButton(list, area, decoration, i, over, over && down))
                    UIWindowButtons.Paint(list, area, icon, over, over && down, i == 2, skin.TextColor, i == 2 && !Maximized ? WindowCorner * Unit : 0.0f);
            }
        }

        // The window is told where its maximise button is, for Windows 11 to bring Snap Layouts up over it, and where the
        // bar is and what on it isn't, for the system caption hit test on Windows and SDL's drag area elsewhere.
        if (GameEngine.Instance?.WindowManager is { CustomFrame: true } window && Module is { } module)
        {
            window.MaximizeButton = ShowsWindowButtons ? InWindow(module, ButtonBounds(1)) : default;
            if (WindowsCaption || (window.Features & Horizon.Platform.PlatformFeatures.DragArea) != 0)
                window.SetDragArea(Visible ? InWindow(module, Bounds) : default, Holes(module));
        }

        list.EndParts();
    }

    // What on the bar a press goes to rather than moving the window, its buttons and whatever is in it (a menu bar, tabs),
    // into a list kept from one paint to the next
    private readonly List<System.Drawing.RectangleF> holes = [];
    private static readonly bool WindowsCaption = OperatingSystem.IsWindows() &&
        Environment.GetEnvironmentVariable("HORIZON_WIN_CAPTION") != "ui";

    private ReadOnlySpan<System.Drawing.RectangleF> Holes(UIModule module)
    {
        holes.Clear();
        if (ShowsWindowButtons)
        {
            for (int i = 0; i < 3; i++)
                holes.Add(InWindow(module, ButtonBounds(i)));
        }

        if (!ProxyBounds.IsEmpty && HasProxyInteraction)
            holes.Add(InWindow(module, ProxyBounds));

        foreach (UIComponent child in ChildSpan)
        {
            if (child.Visible)
                holes.Add(InWindow(module, child.Bounds));
        }

        // Punch holes for any visible overlay, popup, dialog, or higher module painted over the title bar strip
        // so Windows HTCAPTION hit-testing never steals clicks from fullscreen overlays or floating windows.
        AddOverlayHoles(module);

        return System.Runtime.InteropServices.CollectionsMarshal.AsSpan(holes);
    }

    private void AddOverlayHoles(UIModule module)
    {
        UIRect bar = Bounds;
        if (bar.IsEmpty)
            return;

        // Walk up the ancestor chain: any sibling painted AFTER our branch that overlaps the bar punches a hole.
        for (UIComponent? current = this; current?.Parent is { } parent; current = parent)
        {
            var siblings = parent.ChildSpan;
            bool after = false;
            for (int i = 0; i < siblings.Length; i++)
            {
                UIComponent sibling = siblings[i];
                if (!after)
                {
                    if (ReferenceEquals(sibling, current))
                        after = true;
                    continue;
                }

                if (!sibling.Visible || !parent.ShowsChild(sibling) || sibling.IsOnHiddenLayer || sibling.Bounds.IsEmpty)
                    continue;

                if (Intersects(bar, sibling.Bounds) && HasHitTestableContent(sibling))
                    holes.Add(InWindow(module, Intersect(bar, sibling.Bounds)));
            }
        }

        if (module.ActivePopup is { Bounds.IsEmpty: false } popup && Intersects(bar, popup.Bounds))
            holes.Add(InWindow(module, Intersect(bar, popup.Bounds)));

        var modules = module.Compositor.Modules;
        bool pastSelf = false;
        for (int i = 0; i < modules.Count; i++)
        {
            UIModule other = modules[i];
            if (!pastSelf)
            {
                if (ReferenceEquals(other, module))
                    pastSelf = true;
                continue;
            }

            if (!other.Enabled || !other.Interactive)
                continue;

            var topChildren = other.Root.ChildSpan;
            for (int j = 0; j < topChildren.Length; j++)
            {
                UIComponent child = topChildren[j];
                if (!child.Visible || child.IsOnHiddenLayer || child.Bounds.IsEmpty)
                    continue;

                if (HasHitTestableContent(child))
                {
                    // Convert other module's bounds through world into window pixels; only add if overlapping bar in screen space.
                    var otherRect = InWindow(other, child.Bounds);
                    var barRect = InWindow(module, bar);
                    var overlap = System.Drawing.RectangleF.Intersect(barRect, otherRect);
                    if (!overlap.IsEmpty)
                        holes.Add(overlap);
                }
            }
        }
    }

    private static bool Intersects(UIRect a, UIRect b) =>
        a.Max.X > b.Min.X && a.Min.X < b.Max.X && a.Max.Y > b.Min.Y && a.Min.Y < b.Max.Y;

    private static UIRect Intersect(UIRect a, UIRect b) => new(
        new Vector2(MathF.Max(a.Min.X, b.Min.X), MathF.Max(a.Min.Y, b.Min.Y)),
        new Vector2(MathF.Min(a.Max.X, b.Max.X), MathF.Min(a.Max.Y, b.Max.Y)));

    private static bool HasHitTestableContent(UIComponent component)
    {
        if (!component.Visible || component.IsOnHiddenLayer)
            return false;

        if (component.IsSelfHitTestVisible)
            return true;

        var children = component.ChildSpan;
        for (int i = 0; i < children.Length; i++)
        {
            if (component.ShowsChild(children[i]) && HasHitTestableContent(children[i]))
                return true;
        }

        return false;
    }

    /// <summary>Helper method to say where something of the UI is in the window, in its pixels.</summary>
    private static System.Drawing.RectangleF InWindow(UIModule module, UIRect area)
    {
        var mouse = GameEngine.Instance.Input.Mouse;
        Vector2 a = module.Compositor.viewportCamera.WorldToScreen(module.ToWorld(area.Min)) / mouse.ViewScale + mouse.ViewOrigin;
        Vector2 b = module.Compositor.viewportCamera.WorldToScreen(module.ToWorld(area.Max)) / mouse.ViewScale + mouse.ViewOrigin;
        return System.Drawing.RectangleF.FromLTRB(MathF.Min(a.X, b.X), MathF.Min(a.Y, b.Y), MathF.Max(a.X, b.X), MathF.Max(a.Y, b.Y));
    }

    private static bool HasProxyMenuModifier()
    {
        if (GameEngine.Instance?.Input.Keyboard is not { } keyboard)
            return false;

        return keyboard.Primary || keyboard.Control
            || keyboard.IsDown(Horizon.Input.Key.SuperLeft)
            || keyboard.IsDown(Horizon.Input.Key.SuperRight);
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        pressedPart = PartAt(point);
        draggingProxy = false;

        if (pressedPart == Part.Proxy)
        {
            if (onProxyMenu is not null && HasProxyMenuModifier())
            {
                pressedPart = Part.None;
                onProxyMenu(point);
                return;
            }

            proxyPressPoint = point;
            return;
        }

        if (pressedPart != Part.Bar)
            return;

        // A double click maximises it or brings it back, a press and a drag moves it
        double now = Environment.TickCount64 / 1000.0;
        if (now - lastPress < DOUBLE_CLICK)
        {
            lastPress = -1.0;
            GameEngine.Instance?.WindowManager?.ToggleMaximized();
            return;
        }

        lastPress = now;
        GameEngine.Instance?.WindowManager?.BeginMove();
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        if (pressedPart != Part.Proxy || ProxyPath is not { Length: > 0 } path)
            return;

        if (!draggingProxy && Vector2.Distance(point, proxyPressPoint) > 5.0f)
            draggingProxy = true;

        if (!draggingProxy)
            return;

        // When dragging the document proxy icon past the outer edges of the title bar or window bounds, hand off
        // to the native macOS outgoing file drag session and cancel internal drag state cleanly if accepted.
        bool exitedOuterEdge = point.Y >= Bounds.Max.Y || point.X <= Bounds.Min.X || point.X >= Bounds.Max.X;
        bool exitedWindow = Module is { } module && !module.Frame.IsEmpty && !module.Frame.Contains(point);
        bool exitedBarOnly = !Bounds.Contains(point) && OnProxyDrag is null;
        if ((exitedOuterEdge || exitedWindow || exitedBarOnly) && Horizon.Platform.PlatformMacServices.BeginFileDrag(path))
        {
            draggingProxy = false;
            pressedPart = Part.None;
            OnProxyDragCancel?.Invoke();
            return;
        }

        OnProxyDrag?.Invoke(path, point);
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (pressedPart != Part.Proxy)
            return;

        bool wasDragging = draggingProxy;
        draggingProxy = false;
        pressedPart = Part.None;

        if (wasDragging)
        {
            if (ProxyPath is { Length: > 0 } path)
                OnProxyDrop?.Invoke(path, point);
            else
                OnProxyDragCancel?.Invoke();
            return;
        }

        if (!ProxyBounds.IsEmpty && ProxyBounds.Contains(point))
            onProxyMenu?.Invoke(point);
    }

    protected internal override void OnPointerCancel()
    {
        bool wasDragging = draggingProxy;
        draggingProxy = false;
        pressedPart = Part.None;
        if (wasDragging)
            OnProxyDragCancel?.Invoke();
    }

    protected internal override void OnClick()
    {
        Part part = pressedPart;
        pressedPart = Part.None;
        if (part == Part.Bar || part == Part.Proxy || part != PartAt(Pointer))
            return;

        var window = GameEngine.Instance?.WindowManager;
        switch (part)
        {
            case Part.Minimize:
                window?.Minimize();
                break;
            case Part.Maximize:
                window?.ToggleMaximized();
                break;
            case Part.Close:
                if (OnClose is { } close) close();
                else window?.Close();
                break;
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("title", () => Title, value => Title = value);
        Expose("caption", () => Caption, value => Caption = value);
        Expose("icon", () => Icon, value => Icon = value);
        Expose("icon_file", () => IconFile, value => IconFile = value);
        Expose("icon_color", () => IconColor ?? Vector4.Zero, value => IconColor = value == Vector4.Zero ? null : value);
        Expose("window_buttons", () => WindowButtons, value => WindowButtons = value);
        Expose("height", () => Height, value => Height = MathF.Max(16.0f, value));
        Expose("pixel_sized", () => PixelSized, value => PixelSized = value);
        Expose("text_scale", () => TextScale, value => TextScale = value);
    }
}
