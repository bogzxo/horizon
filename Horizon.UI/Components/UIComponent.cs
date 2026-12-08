using Horizon.Rendering;
using System.Numerics;
using Horizon.Core.Threading;
using Horizon.Platform;
using System.Runtime.CompilerServices;

using Horizon.Logging;

using Horizon.Core.Tweening;
using Horizon.HIDL.Runtime;
using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Which axes a component stretches along to fill the space its parent gives it.
/// </summary>
[Flags]
public enum UIFill
{
    None = 0,
    Horizontal = 1,
    Vertical = 2,
    Both = Horizontal | Vertical
}

/// <summary>
/// The ways a component can make its entrance, see <see cref="UIComponent.Intro"/>. In a layout file that is
/// <c>intro: "pop"</c>, or <c>intro: "slide", intro_offset: vec(-300, 0)</c> to come in from the left.
/// </summary>
public enum UIIntro
{
    /// <summary>It is simply there.</summary>
    None,

    /// <summary>Grows out of nothing, a little too far and back.</summary>
    Pop,

    Fade,

    /// <summary>Slides into its place from <see cref="UIComponent.IntroOffset"/>.</summary>
    Slide
}

/// <summary>
/// The base of everything in a UI, a node in a tree that knows where it sits inside its parent, how to
/// paint itself and what to do with the pointer.
/// A component owns nothing on the GPU. The compositor lays the tree out and paints it on the logic
/// thread, so a component can be created, changed and moved around at any time, from C# or from a script.
/// </summary>
public abstract partial class UIComponent
{
    // Finds the component behind an object a script is holding.
    private static readonly ConditionalWeakTable<Dictionary<string, IRuntimeValue>, UIComponent> scripted = new();

    // Children are replaced wholesale on every change, so the simulation thread can walk the array it has
    // while another thread adds to the tree.
    private readonly Lock childrenLock = new();
    private UIComponent[] children = [];

    private TweenContext? tweens;

    private UIModule? module;
    private Dictionary<string, IRuntimeValue>? script;

    public UIComponent? Parent { get; private set; }

    // The last name handed out, see PaintId
    private static int lastPaintId;

    /// <summary>
    /// The component's own name for what it paints, from a count of the components made, so no two alive at once have the
    /// same one. Cut to what a float holds exactly, the way a quad's key carries it (see <see cref="SpriteItem.Key"/>),
    /// which wraps after sixteen million components and never comes out as 0, the name of nobody.
    /// </summary>
    internal float PaintId { get; } = (int)((uint)Interlocked.Increment(ref lastPaintId) % 0xFFFFFFu) + 1;

    /// <summary>The components inside this one, drawn in order so the last is on top.</summary>
    public IReadOnlyList<UIComponent> Children => children;

    /// <summary>
    /// The children as a span, for the code that walks them every update. Unlike enumerating
    /// <see cref="Children"/> it doesn't allocate.
    /// </summary>
    protected internal ReadOnlySpan<UIComponent> ChildSpan => children;

    /// <summary>The module this component is part of, null while it isn't in one.</summary>
    public UIModule? Module
    {
        get => module;
        internal set => SetModule(value);
    }

    private void SetModule(UIModule? value)
    {
        if (ReferenceEquals(module, value))
            return;

        UIModule? previous = module;
        module = value;
        OnModuleChanged(previous);
        if (value is not null)
        {
            if (pendingFocus)
            {
                pendingFocus = false;
                value.Compositor.Focus = this;
            }
            if (value.Skin is { } activeSkin)
                OnSkinChanged(activeSkin);
        }
        foreach (var child in children)
            child.SetModule(value);
    }

    /// <summary>Called whenever this component's owning <see cref="UIModule"/> changes (subtree attach or detach).</summary>
    protected virtual void OnModuleChanged(UIModule? previous)
    { }

    /// <summary>The point of the parent this component is attached to.</summary>
    public Origin Anchor { get; set; } = Origin.Center;

    /// <summary>
    /// The point of this component that is put on the anchor. Left unset it is the same point as
    /// <see cref="Anchor"/>, so a component anchored to the top left sits in its parent's top left corner.
    /// </summary>
    public Origin? Pivot { get; set; }

    /// <summary>How far from the anchor the component sits. Y points up.</summary>
    public Vector2 Position { get; set; }

    /// <summary>
    /// The size of the component. An axis left at zero is sized automatically, to whatever
    /// the component needs.
    /// </summary>
    public Vector2 Size { get; set; }

    /// <summary>Multiplies the automatic size.</summary>
    public Vector2 Scale { get; set; } = Vector2.One;

    public UIFill Fill { get; set; }

    /// <summary>The space kept clear between the edges of this component and its children.</summary>
    public UIEdges Padding { get; set; }

    /// <summary>
    /// Moves where the component and everything inside it is drawn, away from where the layout put it.
    /// Nothing around it moves along, this is for animating, see <see cref="UITweens"/>. Y points up.
    /// </summary>
    public Vector2 VisualOffset { get; set; }

    /// <summary>
    /// Scales how the component and everything inside it is drawn, around the middle of its bounds.
    /// The layout doesn't notice, unlike with <see cref="Scale"/>.
    /// </summary>
    public Vector2 VisualScale { get; set; } = Vector2.One;

    /// <summary>How see-through the component and everything inside it is drawn, from 0 (not at all) to 1.</summary>
    public float Opacity { get; set; } = 1.0f;

    /// <summary>
    /// The tweens that are animating this component, moved along once per update for as long as the component
    /// is in a UI. See <see cref="UITweens"/> for the ones that come ready made.
    /// </summary>
    [Horizon.Core.HideInInspector]
    public TweenContext Tweens => tweens ?? Interlocked.CompareExchange(ref tweens, new TweenContext(), null) ?? tweens;

    /// <summary>An invisible component, and everything inside it, is neither drawn nor hit by the pointer.</summary>
    public bool Visible { get; set; } = true;

    /// <summary>
    /// The layer the component is on, with everything inside it that doesn't name one of its own. Empty for none.
    /// A layer is a name several parts of a layout share so they can be shown and hidden together, see
    /// <see cref="UIModule.SetLayerVisible"/>, and a layout says which start out hidden with compositor.hidden_layers.
    /// The screens of a menu that are laid over each other in one file,
    /// or an overlay that is only up some of the time. A component on a hidden layer is neither drawn nor hit
    /// by the pointer, but keeps its place in the layout and whatever <see cref="Visible"/> says.
    /// </summary>
    public string Layer { get; set; } = string.Empty;

    /// <summary>The layer the component is on by what it or the nearest thing around it says, empty for none.</summary>
    public string EffectiveLayer
    {
        get
        {
            for (UIComponent? at = this; at is not null; at = at.Parent)
            {
                if (at.Layer.Length > 0)
                    return at.Layer;
            }

            return string.Empty;
        }
    }

    /// <summary>
    /// Whether the component names a layer that is hidden in its module. Whatever is inside of it is hidden with
    /// it, which this doesn't say for them, see <see cref="IsHiddenByLayer"/>.
    /// </summary>
    public bool IsOnHiddenLayer => Layer.Length > 0 && Module is { } owner && owner.IsLayerHidden(Layer);

    /// <summary>Whether the component is out of sight because it, or something it is inside of, is on a hidden layer.</summary>
    public bool IsHiddenByLayer
    {
        get
        {
            for (UIComponent? at = this; at is not null; at = at.Parent)
            {
                if (at.IsOnHiddenLayer)
                    return true;
            }

            return false;
        }
    }

    /// <summary>A disabled component, and everything inside it, ignores the pointer.</summary>
    public bool Enabled { get; set; } = true;

    /// <summary>Where the component ended up when it was last laid out, in its module's space.</summary>
    public UIRect Bounds { get; private set; }

    /// <summary>
    /// What text wrapping round the component goes round (<see cref="Label.WrapAround"/>), null for the box of it. An
    /// <see cref="Image"/> of a file goes by the shape of what is drawn in the file.
    /// </summary>
    public virtual UIWrapShape? WrapShape { get; set; }

    /// <summary>The size the component asked for when it was last laid out.</summary>
    public Vector2 DesiredSize { get; private set; }

    /// <summary>Whether the pointer is over this component.</summary>
    public bool IsHovered { get; internal set; }

    /// <summary>Whether the pointer was pressed on this component and hasn't been released yet.</summary>
    public bool IsPressed { get; internal set; }

    /// <summary>Whether this component is the one the keyboard types into.</summary>
    public bool IsFocused => Module?.Compositor.Focus == this;

    /// <summary>Whether this component and everything above it is visible, so it's on screen at all.</summary>
    public bool VisibleInHierarchy
    {
        get
        {
            for (UIComponent? component = this; component is not null; component = component.Parent)
            {
                if (!component.Visible)
                    return false;
            }
            return true;
        }
    }

    /// <summary>Whether this component and everything above it is enabled.</summary>
    public bool EnabledInHierarchy
    {
        get
        {
            for (UIComponent? component = this; component is not null; component = component.Parent)
            {
                if (!component.Enabled)
                    return false;
            }
            return true;
        }
    }

    /// <summary>
    /// Optional ambient surface context contributed by this component to its descendants (for example a rounded or
    /// translucent card <see cref="Panel"/>). Override in surface-bearing containers.
    /// </summary>
    protected virtual UISurfaceContext? ProvidedSurfaceContext(UISkin skin) => null;

    /// <summary>
    /// Resolves the nearest enclosing <see cref="UISurfaceContext"/> for this component, walking upward through
    /// ancestors so nested controls inherit card rounding and translucency without parent-specific patches.
    /// </summary>
    public UISurfaceContext ResolveSurfaceContext(UISkin skin)
    {
        for (UIComponent? at = Parent; at is not null; at = at.Parent)
        {
            if (at.ProvidedSurfaceContext(skin) is { } ctx)
                return ctx;
        }

        return UISurfaceContext.None;
    }

    /// <summary>
    /// The object scripts see this component as. Its properties are the ones declared in <see cref="DefineScript"/>.
    /// </summary>
    [Horizon.Core.HideInInspector]
    public ObjectValue Object
    {
        get
        {
            if (script is null)
            {
                script = [];
                scripted.Add(script, this);
                DefineScript();
            }
            return new ObjectValue(script);
        }
    }

    private IRuntimeValue? scriptValue;

    /// <summary>Cached boxed <see cref="IRuntimeValue"/> wrapper for <see cref="Object"/>.</summary>
    [Horizon.Core.HideInInspector]
    public IRuntimeValue ScriptValue => scriptValue ??= Object;

    internal bool HasScriptDictionary => script is not null;

    /// <summary>The component a script object belongs to, null if it isn't one of ours.</summary>
    public static UIComponent? FromScript(IRuntimeValue? value) =>
        value is ObjectValue { Properties: not null } obj && scripted.TryGetValue(obj.Properties, out var component)
            ? component
            : null;

    /// <summary>
    /// Puts a component inside this one, taking it out of wherever it was before.
    /// </summary>
    public T Add<T>(T child) where T : UIComponent
    {
        for (UIComponent? component = this; component is not null; component = component.Parent)
        {
            if (component == child)
                throw new InvalidOperationException("A component cannot be put inside itself.");
        }

        child.Parent?.Remove(child);

        lock (childrenLock)
            children = [.. children, child];

        child.Parent = this;
        child.SetModule(module);
        child.OnParentChanged();
        return child;
    }

    /// <summary>
    /// Puts several components inside this one at its end, in their order, each taken out of wherever it was before, the
    /// way <see cref="Add"/> puts in each but with one new array of children for all of them. One at a time, a list
    /// making a few dozen rows copied its children over once for every row. None of them may be in it twice.
    /// </summary>
    internal void AddRange(ReadOnlySpan<UIComponent> arriving)
    {
        if (arriving.IsEmpty)
            return;

        foreach (UIComponent child in arriving)
        {
            for (UIComponent? component = this; component is not null; component = component.Parent)
            {
                if (component == child)
                    throw new InvalidOperationException("A component cannot be put inside itself.");
            }

            child.Parent?.Remove(child);
        }

        lock (childrenLock)
        {
            var grown = new UIComponent[children.Length + arriving.Length];
            children.CopyTo(grown, 0);
            arriving.CopyTo(grown.AsSpan(children.Length));
            children = grown;
        }

        foreach (UIComponent child in arriving)
        {
            child.Parent = this;
            child.SetModule(module);
            child.OnParentChanged();
        }
    }

    /// <summary>
    /// Takes several children out at once, the way <see cref="Remove"/> takes out each but with one new array of children
    /// for what's left. Any that aren't in it are passed over.
    /// </summary>
    internal void RemoveRange(ReadOnlySpan<UIComponent> going)
    {
        if (going.IsEmpty)
            return;

        int gone = 0;
        lock (childrenLock)
        {
            foreach (UIComponent child in children)
            {
                if (going.IndexOf(child, ReferenceEqualityComparer.Instance) >= 0)
                    gone++;
            }
            if (gone == 0)
                return;

            if (gone == children.Length)
            {
                children = [];
            }
            else
            {
                var left = new UIComponent[children.Length - gone];
                int at = 0;
                foreach (UIComponent child in children)
                {
                    if (going.IndexOf(child, ReferenceEqualityComparer.Instance) < 0)
                        left[at++] = child;
                }
                children = left;
            }
        }

        foreach (UIComponent child in going)
        {
            if (child.Parent != this)
                continue;
            child.Parent = null;
            child.SetModule(null);
            child.OnParentChanged();
        }
    }

    /// <summary>
    /// Puts a child somewhere else among its siblings, which is the order they are drawn and laid out in.
    /// </summary>
    /// <param name="index">Where it goes, counted from 0. Past the end is the end.</param>
    public bool MoveChild(UIComponent child, int index)
    {
        lock (childrenLock)
        {
            int from = Array.IndexOf(children, child);
            if (from < 0)
                return false;

            // Moved within one new array, the others shifted along by one between where it was and where it goes
            int to = Math.Clamp(index, 0, children.Length - 1);
            if (to == from)
                return true;
            var moved = (UIComponent[])children.Clone();
            if (to < from)
                Array.Copy(children, to, moved, to + 1, from - to);
            else
                Array.Copy(children, from + 1, moved, from, to - from);
            moved[to] = child;
            children = moved;
        }

        return true;
    }

    /// <summary>
    /// Puts a component inside this one at a place among its children, see <see cref="Add"/> and <see cref="MoveChild"/>.
    /// </summary>
    public T Insert<T>(int index, T child) where T : UIComponent
    {
        Add(child);
        MoveChild(child, index);
        return child;
    }

    public bool Remove(UIComponent child)
    {
        lock (childrenLock)
        {
            int index = Array.IndexOf(children, child);
            if (index < 0)
                return false;

            // One array for what's left, rather than the two halves copied out first and then into it
            var left = new UIComponent[children.Length - 1];
            Array.Copy(children, 0, left, 0, index);
            Array.Copy(children, index + 1, left, index, left.Length - index);
            children = left;
        }

        child.Parent = null;
        child.SetModule(null);
        child.OnParentChanged();
        return true;
    }

    /// <summary>Called once it was put inside something, or taken out of where it was (<see cref="Parent"/> is null then).</summary>
    protected virtual void OnParentChanged()
    { }

    /* Layout. Sizes are worked out from the leaves up, then places are handed out from the root down */

    internal Vector2 MeasureTree(UISkin skin)
    {
        if (!Diagnostics.UIPaintProfile.On)
            return MeasureTreeUntimed(skin);

        Diagnostics.UIPaintProfile.Begin();
        Vector2 measured = MeasureTreeUntimed(skin);
        Diagnostics.UIPaintProfile.End(this, measuring: true);
        return measured;
    }

    private Vector2 MeasureTreeUntimed(UISkin skin)
    {
        if (LaysOutMoving && Visible)
            module?.NoteLayoutMoving();

        var snapshot = children;
        if (Diagnostics.UIPaintProfile.On)
        {
            for (int i = 0; i < snapshot.Length; i++)
            {
                if (MeasuresChild(snapshot[i]))
                    snapshot[i].MeasureTree(skin);
            }
        }
        else
        {
            for (int i = 0; i < snapshot.Length; i++)
            {
                if (MeasuresChild(snapshot[i]))
                    snapshot[i].MeasureTreeUntimed(skin);
            }
        }

        Vector2 automatic = Measure(skin) * Scale;
        Vector2 desired = new(
            Size.X > 0.0f ? Size.X : automatic.X,
            Size.Y > 0.0f ? Size.Y : automatic.Y);

        // One that folds part of itself away asks for what's left of it, see Folding
        desired = Folding(desired);

        // Sliding in or out it asks for as much of that as is out, see UIComponent.Sliding
        if (slideWanted is not null)
            desired = SlidSize(desired);

        DesiredSize = desired;
        return desired;
    }

    /// <summary>Whether <see cref="MeasureTree"/> recurses into <paramref name="child"/>.</summary>
    protected internal virtual bool MeasuresChild(UIComponent child) => true;

    /// <summary>The component and everything in it put in a place, the second half of a layout pass after measuring.</summary>
    public void ArrangeTree(UIRect bounds)
    {
        Bounds = bounds;
        Arrange((slideWanted is null ? bounds : SlidContent(bounds)).Shrink(Padding));
    }

    /// <summary>
    /// The size the component needs when <see cref="Size"/> leaves it up to the component. Its children
    /// have been measured by the time this is called.
    /// </summary>
    protected virtual Vector2 Measure(UISkin skin) => Vector2.Zero;

    /// <summary>
    /// What it asks its parent for out of what it measured or was sized to, for a component that folds part of itself
    /// away and keeps its <see cref="Size"/> for when it opens again (a <see cref="TabPanel"/> folded down to its tabs).
    /// What it was handed, by default.
    /// </summary>
    protected virtual Vector2 Folding(Vector2 desired) => desired;

    /// <summary>
    /// Gives every child its place inside <paramref name="content"/>, which is this component's bounds
    /// less its padding. By default each child goes where its own anchor and position put it.
    /// </summary>
    protected virtual void Arrange(UIRect content)
    {
        foreach (var child in children)
            child.ArrangeTree(child.Place(content));
    }

    /// <summary>
    /// Where the component's anchor, pivot, position and fill put it inside an area.
    /// </summary>
    protected internal UIRect Place(UIRect area)
    {
        Vector2 size = DesiredSize;
        Vector2 anchor = Anchor.ToVector();
        Vector2 pivot = (Pivot ?? Anchor).ToVector();

        // Stretching along an axis leaves nothing to anchor on it.
        if ((Fill & UIFill.Horizontal) != 0)
        {
            size.X = area.Width;
            anchor.X = pivot.X = 0.0f;
        }
        if ((Fill & UIFill.Vertical) != 0)
        {
            size.Y = area.Height;
            anchor.Y = pivot.Y = 0.0f;
        }

        Vector2 center = area.Center + anchor * area.Size + Position - pivot * size;
        return UIRect.FromCenter(center, size);
    }

    /* Painting */

    /// <summary>
    /// How far above the rest of its module the component is drawn. Zero, for nearly everything, is in its place
    /// among its siblings, painter's order. Anything above zero is drawn after everything else in the module (the
    /// higher the later, so the more on top) and gets the pointer first, which is for the odd thing that has to sit
    /// over its neighbours whatever order the layout has them in, a badge over a card, a drag handle. It isn't cut off
    /// by what it is inside of any more. In a layout file that is <c>z: 1</c>.
    /// </summary>
    public int ZOffset { get; set; }

    /// <summary>
    /// What the component sits on, null for nothing, which is what everything sits on unless it says so. Glass (see
    /// <see cref="UIGlass"/>) is a blur of whatever is drawn behind the component, laid inside its bounds before it
    /// paints, and a <see cref="Panel"/> on it paints its background see through. In a layout that's <c>glass: 18</c>,
    /// how far it smears.
    /// </summary>
    public UIGlass? Glass { get; set; }

    /// <summary>
    /// How far the shadow under the component reaches, 0 for none, which is what everything has unless it says so. A
    /// component that is lifted off what's behind it (a card, a dialog) wants one, see <see cref="UIDrawList.Lifted"/>.
    /// It's painted before the component and its glass, as round as the glass. In a layout that's <c>lift: 24</c>.
    /// </summary>
    public float Lift { get; set; }

    /// <summary>How round the corners of the glass under the component are, as round as the box it paints over it.</summary>
    protected virtual float GlassRadius(UISkin skin) => skin.CornerRadius;

    /// <summary>
    /// Where its shadow, glass and lining go. A drawer with <see cref="SlideAsUnit"/> uses its full moving bounds.
    /// A component can draw further in, as a panel does with <see cref="Panel.Inset"/>.
    /// </summary>
    protected virtual UIRect SurfaceBounds => SlideAsUnit && Sliding ? SlidContent(Bounds) : Bounds;

    // The ring round a control the keyboard is on, its part (out of the way of any a component numbers its own) and how
    // far out of it it is
    private const int FOCUS_RING_PART = 0x7F0C;
    private const float FOCUS_RING_GAP = 2.0f;

    /// <summary>How wide the ring round whatever has the keyboard is, the one width every ring is drawn at.</summary>
    internal const float FOCUS_RING_WIDTH = 1.5f;

    /// <summary>
    /// Says this component is being painted showing it has the keyboard, for one that draws its own sign of it rather
    /// than the ring (see <see cref="UICompositor.FocusShownOn"/>). Called from its paint where it draws that sign.
    /// </summary>
    protected void ShowingFocus()
    {
        if (Module is { } owner && IsFocused)
            owner.Compositor.FocusShownOn = this;
    }

    internal void PaintTree(UIDrawList list)
    {
        if (!Visible || Opacity <= 0.0f || IsOnHiddenLayer)
            return;

        // Put aside for after the rest of the module, see ZOffset. Whatever it's inside of can't be painted again as it
        // was without it
        if (ZOffset > 0 && Module is { } owner && owner.Raise(this))
        {
            list.Uncacheable();
            return;
        }

        // What the tweens did to it, with the hover on top, see UIComponent.Hover
        Vector2 offset = VisualOffset, scale = VisualScale;
        if (hoverness > 0.0f)
            ApplyHover(ref offset, ref scale);

        // Out of sight under a clip, further than a frame between two ticks could bring it in from, it has nothing to
        // paint. A settings page painted every one of its rows every tick, and laid out every word of every row
        // scrolled away to have it all cut off again, most of a tick for nothing
        if (offset == Vector2.Zero && scale == Vector2.One && list.OutOfSight(Bounds))
            return;

        // Painted the tick before at the same version in the same place, it's taken out of that list as it was, see
        // PaintVersion. What PaintTree paints of its own (the focus ring, the grips, a lift) goes into the version. Only
        // a component with nothing in it, the version is its own and not its children's
        long version = children.Length == 0 ? PaintVersion : -1;

        // The ring round a control the keyboard is on, said before the paint might be taken as it was, which has it in
        UICompositor? compositor = module?.Compositor;
        bool focusVisible = compositor is { FocusVisible: true };
        bool isFocused = compositor is not null && ReferenceEquals(compositor.Focus, this);
        bool ringed = TabStop && !Focusable && isFocused && EnabledInHierarchy && focusVisible;
        if (ringed)
            compositor!.FocusShownOn = this;
        bool recorded = version >= 0 && offset == Vector2.Zero && scale == Vector2.One && Opacity >= 1.0f && slideWanted is null && !FollowsPointer && !list.LayoutMoves;
        int context = 0;
        if (recorded)
        {
            version = HashCode.Combine(
                HashCode.Combine(version, isFocused, IsHovered, EnabledInHierarchy, focusVisible, ResizePaintStamp, Lift, CompositionPaintStamp),
                Glass);
            context = list.PaintContext(Bounds);
            if (list.TryReuse(PaintId, version, context, Bounds))
                return;
            list.BeginRecord(Bounds);
        }

        // Timed while somebody's finding out what's slow, see UIPaintProfile
        bool timed = Diagnostics.UIPaintProfile.On;
        if (timed)
            Diagnostics.UIPaintProfile.Begin();

        // Every quad is ours by name, see UIDrawList.PushOwner. The animation's frame is named after us too
        list.PushOwner(this);

        // Where the layout put us, while it's moving things about, see UIDrawList.LayoutMoves.
        // Anchor to the top-left corner (Min.X, Max.Y) because Horizon UI is Y-up and top-down content
        // lays out from Max.Y; anchoring to Min.Y makes stationary top-aligned views jiggle vertically
        // when their bottom edge moves (e.g. a bottom panel folding or unfolding underneath an editor).
        bool laidOut = list.LayoutMoves;
        if (laidOut)
            list.PushLaidFrame(new Vector2(Bounds.Min.X, Bounds.Max.Y));

        // Fade drawers a little during the slide unless the surface and contents travel together at full opacity.
        float opacity = slideWanted is null || SlideAsUnit ? Opacity : Opacity * (SLIDE_FADE + (1.0f - SLIDE_FADE) * SlideAmount);
        bool animated = offset != Vector2.Zero || scale != Vector2.One || opacity < 1.0f;
        if (animated)
            list.PushVisual(offset, scale, Bounds.Center, opacity);

        // Going where the pointer goes, see FollowsPointer
        bool follows = FollowsPointer && Module is not null;
        if (follows)
            list.PushFollowFrame(Module!.Compositor.Pointer.Position);

        // What's in it is laid out whole while it slides, the part that's gone is cut off at its edge
        bool sliding = slideWanted is not null;
        if (sliding)
            list.PushClip(Bounds);

        UIRect surface = SurfaceBounds;
        UIDrawList.UIGlassMark under = list.GlassMark();
        if (Lift > 0.0f)
            list.Lifted(surface, GlassRadius(list.Skin), Lift);

        if (Glass is { } glass)
            list.Glass(surface, GlassRadius(list.Skin), glass, list.Skin.PanelColor with { W = 1.0f }, under);

        Paint(list);

        if (hoverness > 0.0f && Hover == UIHover.Glow)
            PaintHoverGlow(list);

        PaintChildren(list);

        if (sliding)
            list.PopClip();

        // The keyboard on a control a click doesn't give it to (a button Tab went to), a ring round it in the colour the
        // keyboard is everywhere, as a part of its own so nothing else's quads shift as it comes and goes. Only once the
        // keys moved about, a click on it rings nothing
        if (ringed)
        {
            list.BeginPart(FOCUS_RING_PART);
            float out_ = FOCUS_RING_GAP;
            UIRect ring = new(Bounds.Min - new Vector2(out_), Bounds.Max + new Vector2(out_));
            list.RoundOutline(ring, GlassRadius(list.Skin) + out_, FOCUS_RING_WIDTH, list.Skin.Palette.Highlight);
            list.EndParts();
        }

        // The tabs of the edges that can be dragged, over whatever is in it
        if (Resizable != UIResize.None)
            PaintGrips(list);

        if (follows)
            list.PopFollowFrame();

        if (animated)
            list.PopVisual();

        if (laidOut)
            list.PopLaidFrame();

        list.PopOwner();

        if (recorded)
            list.EndRecord(PaintId, version, context, this);

        if (timed)
            Diagnostics.UIPaintProfile.End(this);
    }

    /// <summary>
    /// A number that's another whenever what the component paints of itself and what's in it would come out
    /// differently (its text, its scroll, what's lit), so that painted the tick before at the same version in the same
    /// place it's taken out of the list painted then and not painted again. Less than 0, the usual, for painting every
    /// tick, which is always right. Only for what paints a lot out of a lot of state (the code editor), and only
    /// worth trusting once <c>HORIZON_UI_REUSE_CHECK=1</c> has run it through everything and found nothing.
    /// </summary>
    protected virtual long PaintVersion => -1;

    /// <summary>Tries to reuse a previously recorded sub-slice for this component under <paramref name="version"/> and <paramref name="bounds"/>.</summary>
    protected bool TryReuseSlice(UIDrawList list, UIRect bounds, long version, out int context)
    {
        context = list.PaintContext(bounds);
        return PaintId != 0.0f && list.TryReuse(-PaintId, version, context, bounds);
    }

    /// <summary>Starts recording a component sub-slice after <see cref="TryReuseSlice"/> returns false.</summary>
    protected static void BeginSliceRecord(UIDrawList list) => list.BeginRecord();

    /// <summary>Starts recording a component sub-slice with translation metadata after <see cref="TryReuseSlice"/> returns false.</summary>
    protected static void BeginSliceRecord(UIDrawList list, UIRect bounds) => list.BeginRecord(bounds);

    /// <summary>Ends a sub-slice recording started by <see cref="BeginSliceRecord"/>.</summary>
    protected void EndSliceRecord(UIDrawList list, long version, int context)
    {
        if (PaintId != 0.0f)
            list.EndRecord(-PaintId, version, context, this);
    }

    /// <summary>
    /// Whether its layout is on its way somewhere (sliding in or out, folding), which moves it and what's round it about
    /// a little every tick, see <see cref="UIDrawList.LayoutMoves"/>.
    /// </summary>
    protected internal virtual bool LaysOutMoving => slideWanted is not null;

    /// <summary>
    /// Whether it's being moved by the pointer right now, a window dragged by its title bar. Drawn, it goes where the
    /// pointer is as every frame is drawn rather than where the pointer was when the tick laid it out, see
    /// <see cref="UIDrawList.PushFollowFrame"/>. Only what moves by exactly as much as the pointer does says so.
    /// </summary>
    protected internal virtual bool FollowsPointer => false;

    /// <summary>
    /// Draws the children, on top of the component and in their order. A component that wants something
    /// around all of them (a clip) or on top of all of them (a scroll bar) does it here.
    /// </summary>
    protected virtual void PaintChildren(UIDrawList list)
    {
        foreach (var child in children)
        {
            if (ShowsChild(child))
                child.PaintTree(list);
        }
    }

    /// <summary>
    /// Draws the component into its <see cref="Bounds"/>. Its children are drawn afterwards, on top.
    /// </summary>
    protected virtual void Paint(UIDrawList list)
    { }

    /* Updating */

    private bool scrollStarting;

    // Wheel input is routed before Update. The first dt after application-idle includes time
    // before this gesture existed; do not spend that time advancing its new animation.
    protected void BeginScrollMotion(bool alreadyMoving) => scrollStarting |= !alreadyMoving;

    protected float ScrollMotionDelta(float dt)
    {
        bool starting = scrollStarting;
        scrollStarting = false;
        return starting ? MathF.Min(dt, 1.0f / 60.0f) : dt;
    }

    internal void UpdateTree(float dt)
    {
        // Something on its way somewhere is drawn at the full rate, however long ago the input that started it was
        if (tweens is { } playing)
        {
            playing.Tick(dt);
            if (playing.MovedFinite)
                Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
        }

        // Still settling back down after the hover was taken off is a hover as well
        if (Hover != UIHover.None || hoverness > 0.0f)
            StepHover(dt);

        if (slideWanted is not null)
            StepSlide(dt);

        // Until the first scene is up, with HORIZON_LOG_STARTUP, an update that takes a while says what it is, for what a
        // program's start goes on
        if (Horizon.Core.Diagnostics.StartupTrace.On && !Horizon.Core.Diagnostics.StartupTrace.SceneReady)
        {
            long allocated = GC.GetAllocatedBytesForCurrentThread(), started = System.Diagnostics.Stopwatch.GetTimestamp();
            Update(dt);
            double took = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds;
            if (took >= 3.0)
                Horizon.Logging.Log.Info($"[Startup] a {GetType().Name} updated in {took:0.0} ms, {(GC.GetAllocatedBytesForCurrentThread() - allocated) / 1024} KB");
        }
        else
            Update(dt);

        foreach (var child in children)
            child.UpdateTree(dt);
    }

    /// <summary>Called once per state update, on the simulation thread.</summary>
    protected virtual void Update(float dt)
    { }

    internal void NotifySkinChanged(UISkin skin)
    {
        OnSkinChanged(skin);
        foreach (var child in children)
            child.NotifySkinChanged(skin);
    }

    /// <summary>Called recursively when the owning module's active <see cref="UISkin"/> changes.</summary>
    protected virtual void OnSkinChanged(UISkin skin)
    { }

    /// <summary>An IME preedit composition update while this component has keyboard focus.</summary>
    public virtual void OnComposition(string text, int cursor, int length)
    { }

    /// <summary>Called when this component loses keyboard focus.</summary>
    public virtual void OnFocusLost() => ClearTextInput();

    /// <summary>Extra paint-cache stamp for transient state not in <see cref="PaintVersion"/> (such as IME preedit).</summary>
    protected virtual int CompositionPaintStamp => 0;

    private IPlatformInput? textInputPlatform;
    private Action<TextInputEdit>? textInputEdit;
    private object? lastTextInputEdit;

    /// <summary>The latest text context of this focused control, if it publishes one.</summary>
    public TextInputContext? TextContext { get; private set; }

    private protected object? LastTextInputEdit => lastTextInputEdit;

    private protected void ClearTextInput()
    {
        if (TextContext is null)
            return;

        TextContext = null;
        textInputEdit = null;
        lastTextInputEdit = null;
        textInputPlatform?.SetTextInputContext(this, null);
        textInputPlatform = null;
    }

    private protected void PublishTextInput(TextInputState state, TextInputRect caret, TextInputLine[] lines, TextInputLine? marked)
    {
        if (textInputEdit is null)
        {
            if (SynchronizationContext.Current is not SimulationContext simulation)
                return;
            // This delegate belongs to this focus session. A callback already posted when focus changes must not edit a
            // control that has since regained focus, even when it still shows the same text.
            Action<TextInputEdit>? session = null;
            session = request => simulation.Post(_ =>
            {
                if (!ReferenceEquals(textInputEdit, session) || !IsFocused || !VisibleInHierarchy || !EnabledInHierarchy)
                    return;
                ApplyTextInput(request);
                lastTextInputEdit = request;
            }, null);
            textInputEdit = session;
        }

        TextContext = new TextInputContext(this, state, caret, lines, marked, textInputEdit, lastTextInputEdit);
        textInputPlatform = Horizon.Engine.GameEngine.Instance?.WindowManager.Host.Input;
        textInputPlatform?.SetTextInputContext(this, TextContext);
    }

    private protected virtual void ApplyTextInput(TextInputEdit edit) { }

    /// <summary>Converts a point in this component's module (Y-up) to a top-left-origin window point.</summary>
    public Vector2 TextInputWindowPoint(Vector2 point) =>
        TryTextInputTransform(out var transform) ? transform.Point(point) : point;

    /// <summary>Reports a caret in module coordinates without publishing the text behind it.</summary>
    protected void ReportTextInputRect(UIRect caret)
    {
        if (TryTextInputTransform(out var transform))
        {
            var rect = transform.Rect(caret);
            Horizon.Engine.GameEngine.Instance?.WindowManager.Host.Input.SetTextInputRect(
                (int)MathF.Round(rect.X), (int)MathF.Round(rect.Y),
                Math.Max(1, (int)MathF.Round(rect.Width)), Math.Max(1, (int)MathF.Round(rect.Height)));
        }
    }

    private protected bool TryTextInputTransform(out TextInputTransform transform)
    {
        transform = default;
        if (Module is not { } owner || Horizon.Engine.GameEngine.Instance?.WindowManager is not { IsRunning: true } window)
            return false;

        Vector2 viewport = window.ViewportSize;
        var camera = owner.Compositor.viewportCamera.Bounds;
        if (camera.Width <= 0 || camera.Height <= 0 || viewport.X <= 0 || viewport.Y <= 0)
            return false;

        Vector2 scale = viewport / Vector2.Max(window.PixelScale, new Vector2(0.01f));
        Vector2 world = owner.ToWorld(Vector2.Zero);
        Vector2 units = owner.ToWorld(Vector2.One) - world;
        var origin = new Vector2((world.X - camera.X) / camera.Width * scale.X,
            (1 - (world.Y - camera.Y) / camera.Height) * scale.Y);
        transform = new TextInputTransform(origin, new Vector2(
            units.X / camera.Width * scale.X, -units.Y / camera.Height * scale.Y));
        return true;
    }

    private protected readonly record struct TextInputTransform(Vector2 Origin, Vector2 Scale)
    {
        public Vector2 Point(Vector2 at) => Origin + at * Scale;

        public TextInputRect Rect(UIRect rect)
        {
            Vector2 topLeft = Point(new Vector2(rect.Min.X, rect.Max.Y));
            return new TextInputRect(topLeft.X, topLeft.Y, rect.Width * Scale.X, -rect.Height * Scale.Y);
        }

        public TextInputLine Line(int start, float x, float top, float height, ReadOnlySpan<char> text, UIFont font,
            float scale, float tabWidth = 0, Func<int, float>? extraWidth = null, bool code = false)
        {
            var boundaries = new float[text.Length + 1];
            boundaries[0] = Origin.X + x * Scale.X;
            char previous = '\0';
            for (int i = 0; i < text.Length; i++)
            {
                char current = text[i];
                int units = code ? CodeTextClusters.Length(text[i..]) : 1;
                if (code && current is not ('\t' or '\n'))
                {
                    // Native APIs still address this cluster in UTF-16. Interpolate its full visual width over that range.
                    if (i > 0 && previous != '\t')
                        x += font.Kerning(previous, current) * scale;
                    float unitWidth = CodeTextClusters.Advance(font, text.Slice(i, units), scale) / units;
                    int end = i + units;
                    for (; i < end; i++)
                    {
                        x += unitWidth + (extraWidth?.Invoke(i) ?? 0);
                        boundaries[i + 1] = Origin.X + x * Scale.X;
                    }
                    i--;
                    previous = current;
                    continue;
                }
                if (current == '\t' && tabWidth > 0)
                    x += tabWidth;
                else if (current != '\n')
                {
                    if (i > 0 && text[i - 1] != '\t')
                        x += font.Kerning(text[i - 1], current) * scale;
                    x += font.Measure(text.Slice(i, 1), scale, markup: false).X;
                }
                x += extraWidth?.Invoke(i) ?? 0;
                boundaries[i + 1] = Origin.X + x * Scale.X;
                previous = current;
            }
            return new TextInputLine(start, Origin.Y + top * Scale.Y, -height * Scale.Y, boundaries);
        }
    }
}
