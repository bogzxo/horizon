using System.Numerics;
using System.Runtime.CompilerServices;

using Horizon.Logging;

using Horizon.Core.Tweening;
using Horizon.HIDL.Runtime;
using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

// What a component does with the pointer and the keyboard, the popups it can show and the entrance it can make.
public abstract partial class UIComponent
{
    /* The pointer */

    /// <summary>
    /// Whether the pointer stops at this component. If it doesn't, the pointer goes through to whatever
    /// is behind, and none of the pointer callbacks are ever called.
    /// </summary>
    protected virtual bool HitTestVisible => false;

    /// <summary>
    /// Optional public override for <see cref="HitTestVisible"/>. Set to <c>false</c> to make a filled panel or
    /// decorative child transparent to pointer hits without subclassing, or <c>true</c> to stop pointer hits.
    /// </summary>
    public bool? IsHitTestVisible { get; set; }

    internal bool IsSelfHitTestVisible => IsHitTestVisible ?? (HitTestVisible || Tooltip.Length > 0);

    /// <summary>
    /// Whether children are cut off at the edges of this component, which also takes whatever of them sticks
    /// out away from the pointer.
    /// </summary>
    protected virtual bool ClipsChildren => false;

    /// <summary>Whether what sticks out of this component is cut off, for whoever looks for what's drawn where.</summary>
    internal bool CutsOffChildren => ClipsChildren;

    /// <summary>
    /// Whether a child is part of what is shown right now. Not shown it is neither drawn nor hit by the pointer,
    /// without anything about the child itself changing (its <see cref="Visible"/> included, which goes into the
    /// file). It is how the pages of a <see cref="TabPanel"/> that aren't open stay out of the way.
    /// </summary>
    protected internal virtual bool ShowsChild(UIComponent child) => true;

    /// <summary>The topmost component under a point, searching this component and everything inside it.</summary>
    /// <param name="moved">How far what this is inside of is drawn from where the layout has it, taken off the point already.</param>
    internal virtual UIComponent? HitTest(Vector2 point, Vector2 moved = default)
    {
        if (!Visible || IsOnHiddenLayer)
            return null;

        // The pointer is where things are drawn, which between two ticks of a scroll or a slide is a little way from
        // where the newest tick laid them out. Hit there, a scroll easing had the hover on a row the pointer wasn't over
        Vector2 drawn = Module?.Compositor.DrawnMove(this) ?? Vector2.Zero;
        point -= drawn - moved;

        // The pointer is where things are drawn, which for a component that is being animated isn't where
        // the layout has them.
        if (VisualOffset != Vector2.Zero || VisualScale != Vector2.One)
        {
            if (VisualScale.X == 0.0f || VisualScale.Y == 0.0f)
                return null;

            point = Bounds.Center + (point - VisualOffset - Bounds.Center) / VisualScale;
        }

        // An edge that can be dragged is found before anything inside of the component is, whatever sits against
        // it (a scroll bar, a button) would have it otherwise. See Resizable
        if (Resizable != UIResize.None && GripAt(point) != UIResize.None)
            return this;

        if (ClipsChildren && !Bounds.Contains(point))
            return null;

        var snapshot = children;
        for (int i = snapshot.Length - 1; i >= 0; i--)
        {
            if (ShowsChild(snapshot[i]) && snapshot[i].HitTest(point, drawn) is { } hit)
                return hit;
        }

        // Something with a tooltip can be pointed at to read it, even what is otherwise only drawn (a label). It
        // takes the press as well then, which a label does nothing with. An explicit IsHitTestVisible override wins.
        bool selfHit = IsHitTestVisible ?? (HitTestVisible || Tooltip.Length > 0);
        return selfHit && Bounds.Contains(point) ? this : null;
    }

    /// <summary>The pointer was pressed on this component.</summary>
    protected internal virtual void OnPointerDown(Vector2 point)
    { }

    /// <summary>The pointer is still held after being pressed on this component, wherever it is by now.</summary>
    protected internal virtual void OnPointerDrag(Vector2 point)
    { }

    /// <summary>The pointer that was pressed on this component was released, anywhere.</summary>
    protected internal virtual void OnPointerUp(Vector2 point)
    { }

    /// <summary>The pointer was pressed and released on this component.</summary>
    protected internal virtual void OnClick()
    { }

    /// <summary>
    /// The mouse wheel was turned over this component or something inside it. Whoever has a use for it says
    /// so by returning true, otherwise the component it is in gets asked.
    /// </summary>
    /// <param name="delta">How many notches, positive away from the user (up).</param>
    protected internal virtual bool OnScroll(float delta) => false;

    /// <summary>
    /// The wheel or trackpad was turned sideways over this component or something inside it. Same contract as
    /// <see cref="OnScroll"/>, whoever scrolls sideways says so by returning true.
    /// </summary>
    /// <param name="delta">How many notches, positive to the right, the way the content follows a finger. Fractional for a trackpad.</param>
    protected internal virtual bool OnScrollX(float delta) => false;

    /// <summary>
    /// A trackpad was pinched over this component or something inside it. Same contract as <see cref="OnScroll"/>.
    /// </summary>
    /// <param name="amount">The change of size since the last event of the pinch, 0.02 for two per cent bigger (see <c>PreciseScroll.PinchFactor</c>).</param>
    protected internal virtual bool OnMagnify(float amount) => false;

    /// <summary>The trackpad was double tapped with two fingers over this component or something inside it (smart zoom), true when it was used.</summary>
    protected internal virtual bool OnSmartMagnify() => false;

    /// <summary>
    /// A Force Touch trackpad transitioned into a deep force click (stage 2) over this component or something inside it.
    /// Return true to stop bubbling up the hierarchy.
    /// </summary>
    /// <param name="point">Where the pointer is, in the module's layout units.</param>
    public virtual bool OnForceClick(Vector2 point) => false;

    /// <summary>
    /// A two-finger trackpad rotation gesture occurred over this component or something inside it.
    /// Return true to stop bubbling up the hierarchy.
    /// </summary>
    /// <param name="degrees">Rotation delta in degrees since the last update.</param>
    /// <param name="point">Where the pointer is, in the module's layout units.</param>
    public virtual bool OnRotate(float degrees, Vector2 point) => false;

    /// <summary>
    /// A multi-finger trackpad swipe gesture occurred over this component or something inside it.
    /// Return true to stop bubbling up the hierarchy.
    /// </summary>
    /// <param name="direction">Net swipe direction (positive left, negative right).</param>
    /// <param name="point">Where the pointer is, in the module's layout units.</param>
    public virtual bool OnSwipe(int direction, Vector2 point) => false;

    /// <summary>Whether the delta <see cref="OnScroll"/> or <see cref="OnScrollX"/> is being given is a trackpad's, continuous and in fractions of a notch.</summary>
    protected static bool PreciseWheel => UIWheel.Precise;

    /// <summary>Whether wheel input represents scrolling distance, rather than zooming or editing a value.</summary>
    protected internal virtual bool UsesScrollSpeed => false;

    /// <summary>The visible content area that defines one page of wheel movement.</summary>
    internal virtual UIRect WheelViewport => Bounds;

    /// <summary>Whether an end spring has taken over from scrolling, so a released finger must stop pushing it.</summary>
    protected internal virtual bool HasOverscroll => false;

    /// <summary>
    /// Whether a turn of the wheel by <paramref name="delta"/> (up positive, as <see cref="OnScroll"/> has it) would go on
    /// past the end it's scrolled to: true at that end, false with room to go, null for what doesn't scroll at all. One
    /// stretched past an end isn't at it, a turn back is its own. See UICompositor.GiveWheel.
    /// </summary>
    protected internal virtual bool? ScrollEnd(float delta) => null;

    // What a finger dragged that didn't add up to a whole notch yet, see OnPan
    private float panCarry, panCarryX;

    /// <summary>How far a finger drags for one notch of the wheel, on whatever scrolls by notches and has no OnPan of its own.</summary>
    internal const float PAN_NOTCH = 48.0f;

    /// <summary>
    /// A finger dragged over this component or something inside it, and the drag is a scroll (see
    /// <see cref="UICompositor.TouchSlop"/>). The content goes along with the finger. True when it scrolled, false at
    /// the end it can't go past, which hands the rest to whatever it's inside of. By default anything that scrolls by
    /// the wheel (<see cref="UsesScrollSpeed"/>) is turned a notch for every <see cref="PAN_NOTCH"/> units.
    /// </summary>
    /// <param name="delta">How far the finger moved since the last time, in the layout's units, Y up.</param>
    protected internal virtual bool OnPan(Vector2 delta)
    {
        if (!UsesScrollSpeed)
            return false;

        // Up the screen is down the content, which is the wheel turned towards the user
        panCarry -= delta.Y / PAN_NOTCH;
        int notches = (int)panCarry;
        if (notches != 0)
            panCarry -= notches;

        // Right across the screen moves content right, which is positive OnScrollX
        panCarryX += delta.X / PAN_NOTCH;
        int notchesX = (int)panCarryX;
        if (notchesX != 0)
            panCarryX -= notchesX;

        if (notches == 0 && notchesX == 0)
            return true;

        bool scrolled = false;
        if (notches != 0)
            scrolled |= OnScroll(notches);
        if (notchesX != 0)
            scrolled |= OnScrollX(notchesX);
        return scrolled;
    }

    /// <summary>
    /// Whether a finger pressed here keeps the drag that may follow, rather than having it scroll what this is inside
    /// of. A slider, a colour, an edge that sizes, a window's title bar, a scroll bar. Asked as the finger goes down,
    /// and a press that doesn't keep its drag inside something that scrolls isn't handed to the component until it's
    /// clear it's no scroll (a tap, a drag sideways, a long hold).
    /// </summary>
    /// <param name="point">Where the finger went down, in the layout's units.</param>
    protected internal virtual bool KeepsTouchDrag(Vector2 point) => GripAt(point) != UIResize.None;

    /// <summary>
    /// The press on this component was taken away, a finger that turned out to be scrolling, held for a context menu,
    /// or cancelled by the system. Nothing is released and nothing is clicked.
    /// </summary>
    protected internal virtual void OnPointerCancel()
    { }

    /// <summary>
    /// What the other button of the pointer (right click) does on this component, or on anything inside it that has
    /// nothing of its own. Called with where the pointer is, in the layout's units. Usually shows a
    /// <see cref="ContextMenu"/>. Null for nothing, the compositor's <see cref="UICompositor.ContextRequested"/> gets it then.
    /// </summary>
    public Action<Vector2>? OnContextMenu { get; set; }

    /* Driving the UI without a pointer, a gamepad or the keyboard walking from one component to the next, see UINavigator */

    /// <summary>
    /// Whether the component is the one a <see cref="UINavigator"/> is on. It is drawn lit the way the pointer lights
    /// it, and pressing the confirm button does what a click would (<see cref="OnActivate"/>).
    /// </summary>
    public bool IsSelected { get; internal set; }

    /// <summary>
    /// Whether a navigator stops at this component. Buttons, toggles, selectors, sliders and text boxes do, labels
    /// and panels don't.
    /// </summary>
    protected internal virtual bool Navigable => false;

    /// <summary>What the confirm button does to this component while it is selected. A click, for most things.</summary>
    protected internal virtual void OnActivate()
    { }

    /// <summary>
    /// What left and right (or a stick) do to this component while it is selected. A selector steps through its
    /// options, a slider moves. Whoever has a use for it says so by returning true, otherwise the navigator moves on.
    /// </summary>
    /// <param name="step">-1 for left, 1 for right.</param>
    protected internal virtual bool OnAdjust(int step) => false;

    /// <summary>
    /// What a direction does inside of this component while it is selected, before the navigator moves on to another
    /// one, a list box moves its choice up and down. Whoever has a use for it says so by returning true, and false at
    /// the end of what it has, so the next press leaves it.
    /// </summary>
    /// <param name="right">1 for right, -1 for left, 0 for neither.</param>
    /// <param name="down">1 for down, -1 for up, 0 for neither.</param>
    protected internal virtual bool OnNavigate(int right, int down) => false;

    /// <summary>
    /// What is written in a box next to the pointer when it rests on the component for a moment. Empty for nothing.
    /// In a layout file that is <c>tooltip: "Starts the fight"</c>.
    /// </summary>
    public string Tooltip { get; set; } = string.Empty;

    /// <summary>
    /// What a text is to be shown as, a key (<c>@main_menu.quit</c>) being the text by it in the texts of the compositor the
    /// component is in, or else of the game's language (<see cref="Horizon.Content.Localisation.Resolve"/>). Every component that shows
    /// a text the program or a layout gave it goes through this. Makes no garbage.
    /// </summary>
    protected internal string Resolve(string text) => Module?.Compositor is { } compositor ? compositor.Resolve(text) : Horizon.Content.Localisation.Resolve(text);

    /// <summary>
    /// Whether the tooltip is markdown (headings, **bold**, `code`, lists, see <see cref="Label.Markdown"/>) and the
    /// tags and $(icons) of a label, rather than plain words. A wider box, for a hint about a piece of code say.
    /// </summary>
    public bool TooltipMarkdown { get; set; }

    /// <summary>
    /// The font the code in a markdown tooltip is written in, inline and in blocks, null for the skin's. A code editor's
    /// hover has the signature of what's under the pointer in the editor's own font, it was in the UI's and read as prose.
    /// </summary>
    protected internal virtual Horizon.UI.Drawing.UIFont? TooltipCodeFont(Horizon.UI.Skinning.UISkin skin) => null;

    /// <summary>
    /// Helper method to draw the rim that says "this one" around a component a navigator is on. Called by the
    /// components that have no look of their own for it, after they have painted themselves.
    /// </summary>
    protected void PaintSelection(UIDrawList list)
    {
        if (!IsSelected || !EnabledInHierarchy)
            return;

        var skin = list.Skin;
        if (skin.TryGetRegion(SELECTION_REGION, out var marker))
            list.NineSlice(marker, Bounds.Shrink(new UIEdges(-marker.Scale)), Vector4.One);
        else
            list.Frame(Bounds.Shrink(new UIEdges(-SELECTION_RIM)), 2.0f, skin.HighlightColor);
    }

    // The art a skin draws around the chosen one of a group, and how far outside of a component the rim goes without it
    internal const string SELECTION_REGION = "selection";
    private const float SELECTION_RIM = 3.0f;

    /* Popups, what a component shows on top of everything else in its module for a while, the list of a dropdown say */

    /// <summary>Whether this component is the one that has something open on top of its module.</summary>
    public bool IsPopupOpen => Module?.Popup == this;

    /// <summary>
    /// Has the module draw <see cref="PaintPopup"/> on top of everything in it and send the pointer here
    /// first, until <see cref="ClosePopup"/> or a press anywhere else. A module shows one popup at a time.
    /// </summary>
    protected void OpenPopup()
    {
        if (Module is { } owner)
            owner.Popup = this;
    }

    protected void ClosePopup()
    {
        if (Module is { } owner && owner.Popup == this)
            owner.Popup = null;
    }

    /// <summary>Draws what the component has open, after everything else in the module and cut off by nothing.</summary>
    protected internal virtual void PaintPopup(UIDrawList list)
    { }

    /// <summary>
    /// Called when what the component had open was put away, however it was (picked from, a press somewhere else, by
    /// hand), for one that keeps what it was showing to paint it going (see <see cref="PaintClosing"/>).
    /// </summary>
    protected internal virtual void PopupClosed()
    { }

    /// <summary>
    /// Draws what the component had open on its way out, after it was put away, where <see cref="PaintPopup"/> drew it
    /// (see <see cref="UIDrawList.BeginExit"/>). Nothing that's painted here gets the pointer.
    /// </summary>
    /// <param name="closedAt">When it started going, for the exit.</param>
    /// <returns>Whether it's still going, false once there's nothing left to paint.</returns>
    protected internal virtual bool PaintClosing(UIDrawList list, ref float closedAt) => false;

    /// <summary>Whether a point is on what the component has open, in which case the pointer is this component's.</summary>
    protected internal virtual bool PopupContains(Vector2 point) => false;

    /// <summary>
    /// Whether what it has open takes the keys while it's open, a menu the arrows go down and Enter picks from. Nothing
    /// behind it types or hears a shortcut meanwhile, the keyboard stays where it was and gets them again once it shuts.
    /// </summary>
    protected internal virtual bool TakesPopupKeys => false;

    /// <summary>The keys pressed this update while what it has open takes them, see <see cref="TakesPopupKeys"/>.</summary>
    protected internal virtual void OnPopupKeys(Horizon.Input.Keyboard keyboard)
    { }

    /* Tweens a layout asks for */

    /// <summary>How the component makes its entrance when <see cref="PlayIntro"/> is called, which loading a layout does.</summary>
    public UIIntro Intro { get; set; }

    /// <summary>How long the entrance takes, in seconds.</summary>
    public float IntroTime { get; set; } = DEFAULT_INTRO_TIME;

    /// <summary>
    /// How long the component stays hidden before its entrance starts, in seconds. Everything inside of it waits
    /// that long as well, on top of whatever delay it has of its own, a panel that comes in late brings what is in
    /// it in late with it.
    /// </summary>
    public float IntroDelay { get; set; }

    /// <summary>Where a component that slides in comes from, relative to where it belongs, (-300, 0) is from the left.</summary>
    public Vector2 IntroOffset { get; set; }

    /// <summary>
    /// How the entrance is timed, any <see cref="Easing"/> (<c>intro_easing: "out_cubic"</c> in a layout). Null for
    /// what the entrance does by itself, a pop overshoots and settles, a fade and a slide ease out cubic.
    /// </summary>
    public Easing? IntroEasing { get; set; }

    public const float DEFAULT_INTRO_TIME = 0.35f;

    /// <summary>
    /// Plays the entrance of this component and of everything inside it that has one.
    /// </summary>
    /// <param name="delay">Seconds to wait on top of each component's own delay and the delays of whatever it is inside of.</param>
    public void PlayIntro(float delay = 0.0f)
    {
        // As quick as the compositor's AnimationSpeed says, and none at all when it says 0, a UI told to keep still is
        // simply there. The delays go with it, a staggered list waiting on nothing would sit there blank for no reason
        float time = MotionTime(IntroTime);
        float speed = IntroTime > 0.0f && time > 0.0f ? time / IntroTime : 1.0f;
        float wait = (IntroDelay + delay) * speed;
        bool still = Intro != UIIntro.None && time <= 0.0f && IntroTime > 0.0f;

        switch (still ? UIIntro.None : Intro)
        {
            case UIIntro.Pop:
                this.PopIn(time, wait, IntroEasing ?? Easing.OutBack);
                break;

            case UIIntro.Fade:
                this.FadeIn(time, wait, IntroEasing ?? Easing.OutCubic);
                break;

            case UIIntro.Slide:
                this.SlideIn(IntroOffset, time, wait, IntroEasing ?? Easing.OutCubic);
                break;
        }

        if (still)
        {
            VisualOffset = Vector2.Zero;
            VisualScale = Vector2.One;
            Opacity = 1.0f;
        }

        // What is inside waits as long as this does, its delay is theirs as well. A child that made its entrance
        // while its parent was still waiting to make its own showed up on its own in the middle of nothing, or
        // was never seen to come in at all because the parent was still see-through. And one after the other on
        // top of that, for a container that says so
        float step = this is Panel panel ? panel.Stagger : 0.0f;
        var snapshot = children;

        for (int i = 0; i < snapshot.Length; i++)
            snapshot[i].PlayIntro((IntroDelay + delay) + i * step);
    }

    /// <summary>
    /// Whether the pointer or the keys can do anything with this component, a button, a box, a list, rather than something
    /// only drawn. For whoever lists what there is to click (Hex's tools for agents).
    /// </summary>
    public bool IsInteractive => HitTestVisible || Navigable || Focusable || TabStop;

    /// <summary>
    /// Whether the component is on screen as far as it and its parents go, every one of them visible, none on a hidden
    /// layer, each a child its parent is showing (a tab's page that isn't open isn't), in a module that's switched on.
    /// </summary>
    public bool IsShownInHierarchy
    {
        get
        {
            for (UIComponent? at = this; at is not null; at = at.Parent)
            {
                if (!at.Visible || at.IsOnHiddenLayer || (at.Parent is { } parent && !parent.ShowsChild(at)))
                    return false;
            }

            return Module is { Enabled: true };
        }
    }

    /* The keyboard */

    /// <summary>
    /// Whether pressing the pointer on this component gives it the focus. Pressing it anywhere else
    /// takes the focus away again.
    /// </summary>
    protected internal virtual bool Focusable => false;

    /// <summary>
    /// Whether tab is typed into this component while it has the focus rather than moving the focus on, which an
    /// editor of code wants for indenting.
    /// </summary>
    protected internal virtual bool KeepsTab => false;

    /// <summary>
    /// Whether Tab stops on it. Whatever takes the keyboard does, and so does a control a key works (a button, a toggle,
    /// a dropdown) though a click doesn't give it the keyboard, it's drawn with a ring while it has it. Nothing but the
    /// text boxes could be got to with the keys, a dialog's buttons were the mouse's.
    /// </summary>
    protected internal virtual bool TabStop => Focusable;

    /// <summary>
    /// Whether Tab goes round what's in it and no further while the keyboard is in it, a window over the rest (a dialog,
    /// the settings). It went on to whatever was behind, and the keys typed there.
    /// </summary>
    protected internal virtual bool HoldsTab => false;

    /// <summary>
    /// Whether a press on it leaves the keyboard where it was, a menu bar's word or an item of a menu, which do something
    /// and have nothing to type into. A press on anything else that doesn't take the keyboard takes it away, and the
    /// code a menu was opened over had nothing typing into it after.
    /// </summary>
    protected internal virtual bool LeavesFocus => false;

    /// <summary>
    /// Public opt-in equivalent of <see cref="LeavesFocus"/> inherited by descendants: clicking this component
    /// or anything inside it leaves keyboard focus on whatever currently holds it (e.g. an autocomplete popup or toolbar).
    /// </summary>
    public bool PreserveFocus { get; set; }

    /// <summary>Called on the simulation thread when this component gains keyboard focus.</summary>
    public Action? OnFocusGained { get; set; }

    /// <summary>Called on the simulation thread when this component loses keyboard focus.</summary>
    public Action? OnBlur { get; set; }

    /// <summary>
    /// Optional callback invoked when Escape is pressed while focus is on this component or a descendant.
    /// Return <c>true</c> to consume the Escape key.
    /// </summary>
    public Func<bool>? OnEscapePressed { get; set; }

    /// <summary>
    /// Where Tab goes from it, given 1 for Tab and -1 for Shift+Tab, null for the next one along the layout. For an order
    /// the layout doesn't have, a find box going to its replace box before the toggles beside it.
    /// </summary>
    public Func<int, UIComponent?>? TabTo { get; set; }

    /// <summary>
    /// Whether the keys come to it as themselves through <see cref="OnKeyDown"/>, with the modifiers, rather than as the
    /// characters and editing codes of <see cref="OnTextInput"/>. A terminal, which sends them on to a program. Escape
    /// and tab are its own then too, the compositor leaves them alone.
    /// </summary>
    protected internal virtual bool TakesRawKeys => false;

    /// <summary>
    /// Whether this takes typed text, so a platform without a keyboard of its own (a phone) puts its soft keyboard up
    /// while it has the focus. Only for a focus a finger gave it, see <see cref="UICompositor.TouchSlop"/>.
    /// </summary>
    protected internal virtual bool WantsTextInput => false;

    /// <summary>A key pressed (or held) while this has the focus and takes its keys raw, see <see cref="TakesRawKeys"/>.</summary>
    protected internal virtual void OnKeyDown(in UIKeyPress press)
    { }

    /// <summary>
    /// Escape pressed while the focus is in this or anything inside it, with no dialog or popup up for it to close first.
    /// True to say it was taken (a page of settings closing), false to leave it to the next one out and in the end to the
    /// focus being let go of, which is what escape does otherwise.
    /// </summary>
    protected internal virtual bool OnEscape() => OnEscapePressed?.Invoke() == true;

    private bool pendingFocus;

    /// <summary>
    /// Makes this the component the keyboard types into, whether it is <see cref="Focusable"/> by the
    /// pointer or not. If called before the component is attached to a module, focus is applied upon attachment.
    /// </summary>
    public void Focus()
    {
        if (Module is { } owner)
        {
            pendingFocus = false;
            owner.Compositor.Focus = this;
        }
        else
        {
            pendingFocus = true;
        }
    }

    /// <summary>Gives the focus up, if this component has it.</summary>
    public void Unfocus()
    {
        pendingFocus = false;
        if (IsFocused)
            Module!.Compositor.Focus = null;
    }

    /// <summary>
    /// A character was typed while this component had the focus. Backspace arrives as '\b' and
    /// enter as '\n'.
    /// </summary>
    protected internal virtual void OnTextInput(char character)
    { }

    /// <summary>
    /// Text was pasted (control with V) while this component had the focus. A text box types what fits of it,
    /// anything else does nothing with it unless it says otherwise.
    /// </summary>
    protected internal virtual void OnPaste(string text)
    { }

    /// <summary>
    /// Whether a paste with no text comes here too, for a component that looks on the clipboard for more than text (a
    /// picture). Everything else is never handed an empty one.
    /// </summary>
    protected internal virtual bool TakesEmptyPaste => false;
}
