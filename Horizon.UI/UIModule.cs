using System.Numerics;

using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI
{
    /// <summary>
    /// A self contained piece of UI, a tree of components, the script runtime that can build and drive
    /// it, and a position and scale for the lot. A HUD, a menu and a dialog would each be a module.
    /// The components are laid out against the whole screen, so anchoring one to a corner of the
    /// module puts it in that corner of the screen.
    /// </summary>
    public partial class UIModule
    {
        /// <summary>A disabled module is neither updated, drawn nor hit by the pointer.</summary>
        public bool Enabled { get; set; } = true;

        public UICompositor Compositor { get; init; }

        /// <summary>The invisible, screen sized component everything in the module hangs off.</summary>
        public Panel Root { get; } = new();

        private UISkin? explicitSkin;
        private UISkin? lastNotifiedSkin;

        /// <summary>Raised whenever the active <see cref="UISkin"/> for this module changes.</summary>
        public event Action<UISkin>? SkinChanged;

        /// <summary>The skin active for this module (explicit override if assigned, otherwise the compositor's skin).</summary>
        public UISkin? Skin
        {
            get => explicitSkin ?? Compositor.Skin;
            set
            {
                if (ReferenceEquals(explicitSkin, value))
                    return;

                explicitSkin = value;
                if ((value ?? Compositor.Skin) is { } effective && !ReferenceEquals(effective, lastNotifiedSkin))
                    NotifySkinChanged(effective);
            }
        }

        internal UISkin? ExplicitSkin => explicitSkin;

        internal void NotifySkinChanged(UISkin skin)
        {
            if (ReferenceEquals(lastNotifiedSkin, skin))
                return;

            lastNotifiedSkin = skin;
            Root.NotifySkinChanged(skin);
            SkinChanged?.Invoke(skin);
        }

        // The layers that are hidden. Replaced wholesale on every change, so whoever is painting can go on
        // reading the one it has
        private HashSet<string> hiddenLayers = [];

        /// <summary>The layers that are hidden right now, see <see cref="SetLayerVisible"/>.</summary>
        public IReadOnlyCollection<string> HiddenLayers => hiddenLayers;

        /// <summary>
        /// Every layer the components of the module name (see <see cref="UIComponent.Layer"/>), in the order
        /// they are first come across going through the layout.
        /// </summary>
        public IReadOnlyList<string> Layers
        {
            get
            {
                var found = new List<string>();
                Collect(Root, found);
                return found;

                static void Collect(UIComponent component, List<string> into)
                {
                    if (component.Layer.Length > 0 && !into.Contains(component.Layer))
                        into.Add(component.Layer);

                    foreach (UIComponent child in component.ChildSpan)
                        Collect(child, into);
                }
            }
        }

        /// <summary>Whether a layer is hidden. One that nobody has hidden is not, whether anything is on it or not.</summary>
        public bool IsLayerHidden(string layer) => hiddenLayers.Count > 0 && hiddenLayers.Contains(layer);

        /// <summary>
        /// Shows or hides everything on a layer. The components that name it and whatever is inside of them.
        /// What is hidden this way is neither drawn nor hit by the pointer. Nothing about the components
        /// themselves changes, so this is as good for an editor putting things out of the way while something
        /// under them is worked on as it is for a game switching between the screens of one layout.
        /// </summary>
        public void SetLayerVisible(string layer, bool visible)
        {
            if (layer.Length == 0 || visible == !hiddenLayers.Contains(layer))
                return;

            var changed = new HashSet<string>(hiddenLayers);
            if (visible)
                changed.Remove(layer);
            else
                changed.Add(layer);

            hiddenLayers = changed;
        }

        /// <summary>Shows every layer again.</summary>
        public void ShowAllLayers() => hiddenLayers = [];

        public IReadOnlyList<UIComponent> Components => Root.Children;

        /// <summary>Moves the whole module, in the world space of the compositor's camera.</summary>
        public Vector2 Position { get; set; }

        /// <summary>
        /// Scales the whole module. Components keep their places relative to the screen. One anchored
        /// to a corner stays in that corner and simply gets bigger.
        /// </summary>
        public Vector2 Scale { get; set; } = Vector2.One;

        /// <summary>
        /// The screen the module was designed for, in units of its layout. A layout file says so with
        /// <c>compositor.design({ size: vec(1600, 900), fit: "contain" })</c>. Null for a module that just takes
        /// whatever screen it's given at the compositor's scale (and its <see cref="UICompositor.DesignSize"/>).
        /// How it is fitted to the real screen is <see cref="Fit"/>.
        /// </summary>
        public Vector2? DesignSize { get; set; }

        /// <summary>
        /// How a module with a <see cref="DesignSize"/> is put on a screen that is another shape. See <see cref="UIFit"/>.
        /// </summary>
        public UIFit Fit { get; set; } = UIFit.Contain;

        /// <summary>
        /// How many units of the camera a unit of the layout comes to right now, the compositor's
        /// <see cref="UICompositor.UIScale"/>, or for a module with a <see cref="DesignSize"/> whatever fits that
        /// design to the screen times the player's <see cref="UICompositor.Scale"/>. Worked out every update.
        /// </summary>
        public float UnitScale { get; private set; } = 1.0f;

        /// <summary>
        /// The rectangle (in the module's own units) the components were laid out in last, the screen as the
        /// module sees it, or for a contained design the design itself sitting in the middle of it. What an
        /// editor draws a box around.
        /// </summary>
        public UIRect Frame { get; private set; }

        /// <summary>
        /// Draws a box around <see cref="Frame"/> in this colour, over everything in the module. For an editor
        /// that wants the edges of the layout shown, null (no box) for anything else.
        /// </summary>
        public Vector4? FrameColor { get; set; }

        /// <summary>An optional backing surface for a designer artboard; content paints above it.</summary>
        public Vector4? FrameBackground { get; set; }

        /// <summary>
        /// The screen the module is laid out against, in its own space. Left unset that is whatever the camera
        /// sees. Set, the module is laid out as if that were the screen whatever the real one is, which is how
        /// an editor shows a layout made for another resolution in a corner of its own.
        /// </summary>
        public UIRect? Viewport { get; set; }

        /// <summary>
        /// Cuts everything in the module off at the edges of a rectangle of its own space, for a module that
        /// is shown inside of something (an editor's canvas) and mustn't spill out of it.
        /// </summary>
        public UIRect? Clip { get; set; }

        /// <summary>
        /// Whether the pointer reaches the module. Off, it is only looked at. Nothing in it hovers, presses or
        /// takes the focus.
        /// </summary>
        public bool Interactive { get; set; } = true;

        /// <summary>Whether the engine's layout debugger draws over the module and lists it.</summary>
        public bool ShowInLayoutDebugger { get; set; } = true;

        /// <summary>
        /// The component that has something open on top of everything else in the module (the list of a
        /// dropdown), null when nothing does. See <see cref="UIComponent.OpenPopup"/>.
        /// </summary>
        public UIComponent? Popup
        {
            get => popup;
            internal set
            {
                if (popup == value)
                    return;

                // What was open is painted going for a moment more, by whoever had it
                if (popup is { } old)
                {
                    old.PopupClosed();
                    closingPopup = old;
                    closingAt = -1.0f;
                }

                popup = value;
            }
        }

        private UIComponent? popup;

        /// <summary>The open popup if it is still attached, shown in hierarchy and enabled; null otherwise.</summary>
        public UIComponent? ActivePopup =>
            popup is { } open && open.Module == this && open.IsShownInHierarchy && open.EnabledInHierarchy ? open : null;

        // What was put away and is still being painted going, and when it started going
        private UIComponent? closingPopup;
        private float closingAt = -1.0f;

        private UINavigator? navigation;

        /// <summary>
        /// Walks the module without a pointer, for a gamepad or the keyboard, see <see cref="UINavigator"/>. Made the
        /// first time somebody asks, and nothing until they do.
        /// </summary>
        public UINavigator Navigation => navigation ??= new UINavigator(this);

        /// <summary>The dialog that is up over the module (see <see cref="UIDialog"/>), null for none.</summary>
        public UIDialog? Dialog
        {
            get
            {
                // On top of everything, which is the end of the list
                var children = Root.Children;
                for (int i = children.Count - 1; i >= 0; i--)
                {
                    // one fading out after it was closed is not up any more
                    if (children[i] is UIDialog { IsOpen: true } dialog)
                        return dialog;
                }

                return null;
            }
        }

        // What a tooltip says and where it goes, set by the compositor for the module the pointer is resting in
        private string? tooltip;
        private bool tooltipMarkdown;
        private Vector2 tooltipAt;

        // When the tooltip showing was first painted, by the draw list's clock, for its entrance
        private float tooltipOpenedAt = -1.0f;

        // Where the tooltip was last painted, nothing while none was
        private UIRect tooltipBox;

        public UIModule(UICompositor compositor)
        {
            Compositor = compositor;
            Root.Module = this;
        }

        /// <summary>
        /// Has the module draw a tooltip on top of everything in it on its next paint, null for none. Compositor.
        /// </summary>
        /// <param name="point">Where the pointer is, in the module's units.</param>
        /// <param name="markdown">Whether the text is markdown, see <see cref="UIComponent.TooltipMarkdown"/>.</param>
        /// <summary>The text of the tooltip the module has up right now, null while none is, for whoever reads the screen as text.</summary>
        public string? TooltipText => tooltip;

        /// <summary>The box the tooltip up right now was painted in, in the module's units, empty before it's painted.</summary>
        internal UIRect TooltipBox => tooltipBox;

        internal void ShowTooltip(string? text, Vector2 point, bool markdown = false)
        {
            // Another tooltip (or none) comes in afresh, the same one stays put
            if (!ReferenceEquals(text, tooltip))
            {
                tooltipOpenedAt = -1.0f;
                tooltipBox = default;
            }

            tooltip = text;
            tooltipAt = point;
            tooltipMarkdown = markdown;
        }

        /// <summary>
        /// Lists the components the keyboard focus can go to (see <see cref="UIComponent.Focusable"/>) in the order of
        /// the layout, the shown and switched on ones.
        /// </summary>
        internal void CollectFocusable(List<UIComponent> into) => CollectFocusable(Root, into);

        /// <summary>Helper method to list what Tab stops on in a component and everything in it, in the order it's laid out in.</summary>
        internal static void CollectFocusable(UIComponent component, List<UIComponent> into)
        {
            if (!component.Visible || component.IsOnHiddenLayer || !component.Enabled || component is UIDialog { IsOpen: false })
                return;

            if (component.TabStop)
                into.Add(component);

            foreach (UIComponent child in component.ChildSpan)
            {
                if (component.ShowsChild(child))
                    CollectFocusable(child, into);
            }
        }

        public T AddComponent<T>(T component) where T : UIComponent => Root.Add(component);

        /// <summary>
        /// Builds the UI a layout file describes into this module, see <see cref="UILayout"/>.
        /// </summary>
        /// <param name="parent">What the top of the layout is put inside of, null for the screen.</param>
        public UILayout LoadLayout(string path, UIComponent? parent = null) => UILayout.Load(this, path, parent);

        public bool RemoveComponent(UIComponent component) => Root.Remove(component);

        /// <summary>Turns a point in the camera's world space into the space the components are laid out in.</summary>
        public Vector2 ToLocal(Vector2 point) => (point - Position * UnitScale) / (Scale * UnitScale);

        /// <summary>Turns a point in the space the components are laid out in into the camera's world space.</summary>
        public Vector2 ToWorld(Vector2 point) => (point * Scale + Position) * UnitScale;

        internal void Update(float dt)
        {
            Root.UpdateTree(dt);
            navigation?.Update();
        }

        /// <summary>
        /// Works out how big a unit of the layout is on this screen, before the pointer is routed. The pointer has
        /// to be turned into the module's units the same way the layout is drawn.
        /// </summary>
        internal void FitTo(UIRect screen)
        {
            // Shown by somebody else (an editor scales and places it itself), or not designed for a screen at all,
            // the compositor's scale it is
            if (Viewport is not null || DesignSize is not { X: > 0.0f, Y: > 0.0f } design || screen.IsEmpty)
            {
                UnitScale = Compositor.UIScale;
                return;
            }

            // Just fits, whichever way round the screen is, and then as big as the player likes their UI
            float fit = MathF.Min(screen.Width / design.X, screen.Height / design.Y);
            UnitScale = MathF.Max(0.01f, fit * Compositor.Scale);
        }

        // Whether something in it laid itself out on the way somewhere this tick and the last, see UIDrawList.LayoutMoves
        private bool layoutMoving, layoutMoved;

        /// <summary>Says something in it is sliding or folding, see <see cref="UIComponent.LaysOutMoving"/>.</summary>
        internal void NoteLayoutMoving() => layoutMoving = true;

        // Whether something laid out came out another size than it measured for, a label wrapped to the width it had
        private bool layoutStale;

        /// <summary>Says the layout just done measured something for a width it didn't get, see <see cref="Label"/>.</summary>
        internal void NoteLayoutStale() => layoutStale = true;

        // How many times a frame it's laid out again for what came out another width, nested ones settle in two, and a label that never agrees can't cost more than that
        private const int LAYOUT_AGAIN = 2;

        internal void Layout(UIRect screen, UISkin skin)
        {
            UISkin effective = explicitSkin ?? skin;
            if (!ReferenceEquals(effective, lastNotifiedSkin))
                NotifySkinChanged(effective);

            layoutMoved = layoutMoving;
            layoutMoving = false;
            Root.MeasureTree(effective);

            // The screen as the module sees it once its own scale and that of the whole UI are taken out,
            // so that scaled back up it covers the real screen exactly.
            Vector2 scale = Scale * UnitScale;
            UIRect seen = Viewport ?? new UIRect(screen.Min / scale, screen.Max / scale);

            // A contained design is its own size whatever the screen, smack in the middle of it. On an ultrawide
            // the sides are left alone instead of the menu being dragged out to the edges of the bloody thing
            Frame = DesignSize is { X: > 0.0f, Y: > 0.0f } design && Fit == UIFit.Contain
                ? UIRect.FromCenter(seen.Center, design)
                : seen;

            layoutStale = false;
            Root.ArrangeTree(Frame);

            // Text that wraps to its width found it out on the way, measured again it's the right height this frame
            for (int again = 0; again < LAYOUT_AGAIN && layoutStale; again++)
            {
                layoutStale = false;
                Root.MeasureTree(effective);
                Root.ArrangeTree(Frame);
            }
        }

        internal void Paint(UIDrawList list)
        {
            // A module whose root is hidden and that has no frame decoration, popups, tooltip or raised components paints nothing,
            // so skip opening a transform frame and clip for it.
            if (!Root.Visible && FrameBackground is null && FrameColor is null && closingPopup is null && Popup is null && tooltip is null && raisedShown.Length == 0)
                return;

            // Where a module is counts in units of the layout like everything in it, so it scales along.
            list.SetTransform(Position * UnitScale, Scale * UnitScale);

            if (Clip is { } clip)
                list.PushClip(clip);

            // The tick a slide stops is laid out in frames as well, the frame between it and the one before moves too
            list.LayoutMoves = layoutMoving || layoutMoved;
            if (FrameBackground is { } backing)
                list.Rect(Viewport ?? Frame, backing);
            Root.PaintTree(list);
            PaintRaised(list);
            list.LayoutMoves = false;

            // The edges of the layout, for whoever is editing it
            // and of the screen it's being shown on, fainter, when that's another shape than what it's made for
            if (FrameColor is { } frameColor)
            {
                float width = 2.0f / MathF.Max(0.01f, Scale.X);
                list.Outline(Frame, width, frameColor);

                if (Viewport is { } screen && screen != Frame)
                    list.Outline(screen, width * 0.5f, frameColor with { W = frameColor.W * 0.4f });
            }

            if (Clip is not null)
                list.PopClip();

            // What was open going away, under whatever is open now. Each as painted by its own component, so a list
            // that drops down and the one going away under it never have their rows blended into each other's
            if (closingPopup is { } going)
            {
                list.PushOwner(going);
                if (!(going.Module == this && going.IsShownInHierarchy && going.PaintClosing(list, ref closingAt)))
                    closingPopup = null;
                list.PopOwner();
            }

            // Whatever is open goes on top of the lot, and isn't cut off by what its owner is inside of.
            if (Popup is { } open)
            {
                if (open.Module == this && open.IsShownInHierarchy)
                {
                    list.PushOwner(open);
                    open.PaintPopup(list);
                    list.PopOwner();
                }
                else
                    Popup = null;
            }

            // And a tooltip over everything, popups included, as painted by its text. Another tooltip is another
            // text, which comes in afresh instead of the last one's box sliding over to it
            if (tooltip is { Length: > 0 } text)
            {
                list.PushOwner(text);
                if (tooltipMarkdown)
                    Compositor.TooltipRich.CodeFont = Compositor.TooltipOf?.TooltipCodeFont(list.Skin);
                tooltipBox = UITooltip.Paint(list, this, text, tooltipAt, Compositor.TooltipLines, tooltipMarkdown ? Compositor.TooltipRich : null, ref tooltipOpenedAt);
                list.PopOwner();
            }
        }

        internal UIComponent? HitTest(Vector2 point)
        {
            if (!Interactive)
                return null;

            Vector2 local = ToLocal(point);

            // What is open is on top, so it gets the pointer before anything under it does.
            if (ActivePopup is { } open && open.PopupContains(local))
                return open;

            // Then whatever is raised above the rest, the highest first
            for (int i = raisedShown.Length - 1; i >= 0; i--)
            {
                if (raisedShown[i].HitTest(local) is { } hit)
                    return hit;
            }

            return Root.HitTest(local);
        }

        // The components with a ZOffset that were put aside while the tree was painted, and the ones that were
        // painted last time, which is what is on screen for the pointer
        private readonly List<UIComponent> raised = [];
        private UIComponent[] raisedShown = [];
        private bool paintingRaised;

        /// <summary>
        /// Puts a component aside to be painted after the rest of the module, see <see cref="UIComponent.ZOffset"/>.
        /// False while the raised ones are being painted themselves, when they paint in their place.
        /// </summary>
        internal bool Raise(UIComponent component)
        {
            if (paintingRaised)
                return false;

            raised.Add(component);
            return true;
        }

        private void PaintRaised(UIDrawList list)
        {
            if (raised.Count == 0)
            {
                if (raisedShown.Length > 0)
                    raisedShown = [];
                return;
            }

            // Lowest first, so the highest ends up on top, and two at the same height keep the order they were
            // painted in. Sorted by hand, there are never more than a handful and List.Sort makes no promise about
            // keeping equals in order (the comment that was here said it did, the docs say it doesn't, and two
            // badges at the same height swapping over every other frame is no way to live)
            for (int i = 1; i < raised.Count; i++)
            {
                UIComponent moving = raised[i];
                int at = i - 1;
                for (; at >= 0 && raised[at].ZOffset > moving.ZOffset; at--)
                    raised[at + 1] = raised[at];

                raised[at + 1] = moving;
            }

            paintingRaised = true;
            foreach (UIComponent component in raised)
                component.PaintTree(list);
            paintingRaised = false;

            // The same ones as last time is the usual case, and no reason for a new array every frame
            bool same = raisedShown.Length == raised.Count;
            for (int i = 0; same && i < raised.Count; i++)
                same = ReferenceEquals(raisedShown[i], raised[i]);

            if (!same)
                raisedShown = [.. raised];

            raised.Clear();
        }

        /// <summary>
        /// The innermost component at a point of the camera's world space, whatever kind it is. Unlike the
        /// pointer this finds labels and panels too, and doesn't care whether the module is interactive.
        /// </summary>
        /// <param name="hidden">Whether components that aren't visible are found as well.</param>
        public UIComponent? FindAt(Vector2 point, bool hidden = false) =>
            UILayoutOverlay.FindUnder(Root, ToLocal(point), hidden);
    }
}
