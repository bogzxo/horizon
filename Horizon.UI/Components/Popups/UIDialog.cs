using Horizon.Rendering;
using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// One of the things a <see cref="UIDialog"/> offers to do, a button along its bottom.
/// </summary>
/// <param name="Label">What the button says.</param>
/// <param name="Picked">What picking it does, after the dialog has closed. Null for a button that only closes it.</param>
/// <param name="Risky">
/// Whether it can do harm (open a file that isn't text as text, throw something away). A dialog whose first choice is
/// risky doesn't make it the one Enter presses, the last (the one Escape picks too) is.
/// </param>
public readonly record struct DialogChoice(string Label, Action? Picked = null, bool Risky = false, Func<bool>? Validate = null);

/// <summary>
/// A question in a box over everything else in its module, a title, a line or two about it and a button for every
/// answer. Nothing behind it can be clicked or walked to until it is answered, and escape is the last answer (the one
/// that changes nothing, by convention). For "save your changes?", "quit?" and the like.
/// <code>
/// UIDialog.Show(module, "Unsaved changes", "The layout has changes that aren't in its file.",
///     new DialogChoice("Save", Save), new DialogChoice("Don't save", Discard), new DialogChoice("Cancel"));
/// </code>
/// One per module at a time, showing another closes the one that is up. It isn't part of any layout file.
/// </summary>
public sealed class UIDialog : Panel
{
    private const float WIDTH = 460.0f;
    // The heading a size up and the line under it what the skin writes, it was seven tenths of that and the hardest
    // thing in a dialog to read
    private const float TITLE_SCALE = 1.25f;
    private const float TEXT_SCALE = 0.95f;

    // A palette dims nothing, it's a quick thing and what's behind it is still what's being worked on (it still takes the
    // pointer). Its card hangs this far under the top of the module rather than in the middle. A question has the soft
    // dim of every modal thing (UIScrim), it was nearly black
    private static readonly Vector4 PaletteShade = Vector4.Zero;
    internal const float PaletteDrop = 88.0f;

    /// <summary>
    /// Whether what's behind it is dimmed, true as it comes. Peek is shown over the code it's about and dims nothing,
    /// it still takes the pointer.
    /// </summary>
    public bool Dims
    {
        get => Color is { W: > 0.0f };
        set => Color = value ? UIScrim.Shade : Vector4.Zero;
    }

    /// <summary>Whether a press outside the card cancels, for palettes and transient previews.</summary>
    public bool DismissOnOutsidePress { get; set; }

    // Whether it's shown as a palette, see ShowPalette
    private bool palette;

    private readonly StackPanel card;
    private readonly Label title, message;
    private readonly StackPanel buttons;
    private readonly DialogChoice[] choices;

    // What the navigator of the module was on before the dialog took it over, to go back to, and what had the keyboard
    private UIComponent? scopeBefore, selectedBefore, focusBefore;

    // Tab goes round its buttons and what's in its body, never out to what's behind
    protected internal override bool HoldsTab => true;

    /// <summary>Called once the dialog has closed, however it was closed.</summary>
    public Action? Closed { get; set; }

    // Internal cleanup hook (e.g., UIChooser cancelling and disposing background search CTS) that cannot be
    // overwritten when a caller assigns Closed.
    internal Action? InternalClosed { get; set; }

    /// <summary>Whether the dialog is up, and not on its way out.</summary>
    public bool IsOpen => Parent is not null && !closing;

    // Fading out after it was closed, there still and taking nothing
    private bool closing;

    // How long it takes to go, a little quicker than it came
    private const float CLOSE_TIME = 0.14f;
    private const float CLOSE_SPRING_RESPONSE = 0.18f;
    private const float CLOSE_SPRING_DAMPING = 1.0f;
    private const float SHEET_INTRO_TIME = 0.26f;
    private const float SHEET_START_OFFSET_Y = 18.0f;
    private const float SHEET_START_SCALE = 0.97f;
    private const float PALETTE_START_SCALE = 0.97f;
    private const float PALETTE_START_OFFSET_Y = 8.0f;
    private const float POPOVER_INTRO_TIME = 0.20f;
    private const float POPOVER_START_SCALE = 0.96f;
    private const float SHAKE_DURATION = 0.34f;

    private enum MotionMode { None, SheetIntro, PopoverIntro, PaletteIntro, Closing }

    // Unified spring state for sheet unfurl, Spotlight-style palette entrance, popover morph,
    // and velocity-preserving exit retargeting, plus horizontal head-shake state (all zero-allocation).
    private UISpring offsetYSpring = new(0.0f);
    private UISpring scaleSpring = new(1.0f);
    private UISpring opacitySpring = new(1.0f);
    private MotionMode motionMode;
    private float shakeElapsed;
    private bool shaking;

    /// <summary>Whether the dialog is presented as a top-anchored sheet (<see cref="ShowSheet"/>).</summary>
    public bool IsSheet { get; private set; }

    internal StackPanel Card => card;

    protected override bool HitTestVisible => !closing && base.HitTestVisible;

    // The exit animation remains visible, but neither the card nor any of its
    // children may take another press or steal the restored keyboard focus.
    internal override UIComponent? HitTest(Vector2 point, Vector2 moved = default) =>
        closing ? null : base.HitTest(point, moved);

    /// <summary>The buttons, one per choice in the order they were given. For tests that want to click one.</summary>
    public IReadOnlyList<Button> Buttons { get; }

    /// <summary>
    /// Between the text and the buttons, empty until somebody puts something in it. This is what makes a dialog
    /// of settings out of a question, rows of whatever there is to set, added after <see cref="Show"/>.
    /// <code>
    /// var dialog = UIDialog.Show(module, "Settings", string.Empty, new DialogChoice("Done"));
    /// dialog.Body.Add(new ToggleButton("Snap to the grid") { OnChanged = on => settings.Snap = on });
    /// </code>
    /// </summary>
    public StackPanel Body { get; }

    private UIDialog(string heading, string text, DialogChoice[] choices)
    {
        this.choices = choices;

        // The shade over everything, which also stops the pointer getting through, eased in with the card rather than
        // slammed on under it
        Fill = UIFill.Both;
        Color = UIScrim.Shade;
        Intro = UIIntro.Fade;
        IntroTime = 0.16f;
        // A background right-click is also dismissal for a palette, never a context
        // menu in the workspace behind a dialog.
        OnContextMenu = DismissOutside;

        card = Add(new StackPanel
        {
            Background = "panel",
            Padding = new UIEdges(32.0f, 28.0f),
            Spacing = 18.0f,
            Intro = UIIntro.Fade,
            IntroTime = 0.18f
        });

        // The heading in bold, a size up from what's under it is a heading only when it's heavier as well
        title = card.Add(new Label($"[b]{heading}[/b]") { Anchor = Origin.Left, Align = Origin.Left });
        message = card.Add(new Label(text) { Anchor = Origin.Left, Align = Origin.TopLeft, Wrap = true, Size = new Vector2(WIDTH, 0.0f) });

        // A dialog that is only its controls has no line of text taking up room over them
        message.Visible = text.Length > 0;
        Body = card.Add(new StackPanel { Anchor = Origin.Left, Spacing = 10.0f });
        buttons = card.Add(new StackPanel { Direction = UIDirection.Horizontal, Anchor = Origin.Right, Spacing = 12.0f });

        var made = new Button[choices.Length];
        for (int i = 0; i < choices.Length; i++)
        {
            int index = i;
            made[i] = new Button(choices[i].Label) { OnPressed = () => Pick(index) };
        }

        // The first is the one to press when there's a choice, in the accent, the last is what Escape picks. A risky one is
        // in the skin's red and never the one the keyboard starts on, a risky first one leaves the keyboard on the last
        // (Cancel, plain) and nothing in the accent. Reset all had Cancel in the accent and Reset all plain next to it
        int primary = made.Length > 1 && !choices[0].Risky ? 0 : -1;
        if (primary >= 0)
            made[primary].Primary = true;
        for (int i = 0; i < made.Length; i++)
            made[i].Danger = choices[i].Risky;

        // Along the bottom in the order they were given from the right, the first at the right end, the way every dialog
        // of the engine's has them (Cancel, Don't save, Save) and (Cancel, Reset all)
        for (int i = made.Length - 1; i >= 0; i--)
            buttons.Add(made[i]);

        Buttons = made;
    }

    /// <summary>
    /// Shows a dialog over a module. The last choice is what escape picks.
    /// </summary>
    public static UIDialog Show(UIModule module, string title, string message, params DialogChoice[] choices)
    {
        if (choices.Length == 0)
            choices = [new DialogChoice("OK")];

        // Only one at a time
        foreach (var other in module.Root.Children)
        {
            if (other is UIDialog { IsOpen: true } open)
            {
                open.Close();
                break;
            }
        }

        // Whatever was popped up in the module goes, a dialog is the top of it (a code editor's completions drew over a palette)
        module.Popup = null;

        var dialog = new UIDialog(title, message, choices);

        // Over every window of the module whatever its z, a question asked from a window raised over the rest (the keys
        // window asking for a key) came up under it, the screen dimmed with nothing to read
        int highest = 0;
        foreach (UIComponent other in module.Root.Children)
            highest = Math.Max(highest, other.ZOffset);
        dialog.ZOffset = highest + 1;

        module.AddComponent(dialog);

        // Walking the UI stays inside the dialog while it is up, and starts on its first button
        var navigation = module.Navigation;
        dialog.scopeBefore = navigation.Scope;
        dialog.selectedBefore = navigation.Current;
        navigation.Scope = dialog;
        Button? starting = dialog.Buttons.FirstOrDefault(button => button.Primary) ?? dialog.Buttons.LastOrDefault();
        if (starting is not null)
            navigation.Select(starting);
        else
            navigation.SelectFirst();

        // It takes the keyboard, on the button Enter presses, and what was typed before it came up is let go of. The keys
        // went on to what was behind it (Enter added a line to the code under a question), and the Enter that picked
        // Close in the palette pressed Save in the question it asked
        dialog.focusBefore = module.Compositor.Focus;
        starting?.Focus();

        dialog.PlayIntro();
        return dialog;
    }

    /// <summary>
    /// Shows a dialog as a top-anchored sheet attached beneath any visible <see cref="TitleBar"/> in the module,
    /// over a soft scrim, with a spring-driven unfurl entrance when motion is enabled.
    /// </summary>
    public static UIDialog ShowSheet(UIModule module, string title, string message, params DialogChoice[] choices)
    {
        UIDialog dialog = Show(module, title, message, choices);
        dialog.IsSheet = true;
        dialog.Color = UIScrim.Shade * 0.75f;
        dialog.card.Anchor = Origin.Top;
        dialog.card.Pivot = Origin.Top;

        float topBar = 0.0f;
        foreach (UIComponent child in module.Root.Children)
        {
            if (child is TitleBar { Visible: true } bar)
            {
                topBar = bar.Bounds.Height;
                break;
            }
        }

        dialog.card.Position = new Vector2(0.0f, -topBar);
        dialog.card.Intro = UIIntro.None;
        dialog.card.Tweens.KillAll();
        dialog.card.Opacity = 1.0f;
        dialog.StartSheetIntro();
        return dialog;
    }

    private void StartSheetIntro()
    {
        if (!UIDrawList.Motion || MotionTime(SHEET_INTRO_TIME) <= 0.0f)
        {
            motionMode = MotionMode.None;
            offsetYSpring.Snap(0.0f);
            scaleSpring.Snap(1.0f);
            opacitySpring.Snap(1.0f);
            card.VisualOffset = card.VisualOffset with { Y = 0.0f };
            card.VisualScale = Vector2.One;
            return;
        }

        offsetYSpring.Snap(SHEET_START_OFFSET_Y);
        offsetYSpring.SetTarget(0.0f);
        scaleSpring.Snap(SHEET_START_SCALE);
        scaleSpring.SetTarget(1.0f);
        opacitySpring.Snap(0.0f);
        opacitySpring.SetTarget(1.0f);
        motionMode = MotionMode.SheetIntro;
        card.VisualOffset = card.VisualOffset with { Y = SHEET_START_OFFSET_Y };
        card.VisualScale = new Vector2(SHEET_START_SCALE);
        card.Opacity = 0.0f;
        Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
    }

    private void StartPaletteIntro()
    {
        if (!UIDrawList.Motion || MotionSpeed <= 0.0f)
        {
            motionMode = MotionMode.None;
            scaleSpring.Snap(1.0f);
            offsetYSpring.Snap(0.0f);
            opacitySpring.Snap(1.0f);
            card.VisualScale = Vector2.One;
            card.VisualOffset = card.VisualOffset with { Y = 0.0f };
            card.Opacity = 1.0f;
            return;
        }

        scaleSpring.Snap(PALETTE_START_SCALE);
        scaleSpring.SetTarget(1.0f);
        offsetYSpring.Snap(PALETTE_START_OFFSET_Y);
        offsetYSpring.SetTarget(0.0f);
        opacitySpring.Snap(0.0f);
        opacitySpring.SetTarget(1.0f);
        motionMode = MotionMode.PaletteIntro;
        card.VisualScale = new Vector2(PALETTE_START_SCALE);
        card.VisualOffset = card.VisualOffset with { Y = PALETTE_START_OFFSET_Y };
        card.Opacity = 0.0f;
        Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
    }

    /// <summary>
    /// Plays a damped horizontal head-shake on the dialog card, snapping back to zero horizontal offset when
    /// finished or when motion is disabled.
    /// </summary>
    public void Shake()
    {
        if (MotionTime(SHAKE_DURATION) <= 0.0f)
        {
            shaking = false;
            shakeElapsed = 0.0f;
            card.VisualOffset = card.VisualOffset with { X = 0.0f };
            return;
        }

        shakeElapsed = 0.0f;
        shaking = true;
    }

    /// <summary>
    /// Shows a dialog as a palette, Spotlight's and VS Code's, a card hanging under the top of the module with nothing on it
    /// but what is put in its <see cref="Body"/> (a box to type in and a list), no heading, no line and no buttons, over a
    /// shade that hardly darkens what's behind. The choices are still there for whatever presses them, and escape is the
    /// last of them as ever. Pressing outside the card also cancels and consumes that press.
    /// </summary>
    public static UIDialog ShowPalette(UIModule module, string title, params DialogChoice[] choices)
    {
        UIDialog dialog = Show(module, title, string.Empty, choices);
        dialog.palette = true;
        dialog.DismissOnOutsidePress = true;
        dialog.Color = PaletteShade;
        dialog.title.Visible = false;
        dialog.buttons.Visible = false;
        dialog.card.Padding = new UIEdges(10.0f, 10.0f, 10.0f, 10.0f);
        dialog.card.Spacing = 0.0f;
        dialog.card.Anchor = Origin.Top;
        dialog.card.Pivot = Origin.Top;
        dialog.card.Position = new Vector2(0.0f, -PaletteDrop);
        dialog.Intro = UIIntro.None;
        dialog.Tweens.KillAll();
        dialog.Opacity = 1.0f;
        dialog.card.Intro = UIIntro.None;
        dialog.card.Tweens.KillAll();
        dialog.StartPaletteIntro();
        return dialog;
    }

    /// <summary>Whether it's shown as a palette (<see cref="ShowPalette"/>).</summary>
    public bool IsPalette => palette;

    // Where a palette was put by something rather than hanging from the top, and how tall the line it's under is
    private Vector2? placedAt;
    private float placedLine;

    /// <summary>
    /// A palette put by a place in its module rather than hanging from the top, its top left corner there, the way
    /// Visual Studio's list of fixes opens by the caret. With no room under the place its bottom goes on the line above
    /// it, a line's height up, and it's kept inside the module either way.
    /// </summary>
    public void PlaceAt(Vector2 point, float lineHeight)
    {
        placedAt = point;
        placedLine = lineHeight;
        card.Anchor = Origin.TopLeft;
        card.Pivot = Origin.TopLeft;

        if (UIDrawList.Motion && MotionTime(POPOVER_INTRO_TIME) > 0.0f)
        {
            card.Tweens.KillAll();
            card.Opacity = 1.0f;
            offsetYSpring.Snap(0.0f);
            card.VisualOffset = card.VisualOffset with { Y = 0.0f };
            opacitySpring.Snap(1.0f);
            scaleSpring.Snap(POPOVER_START_SCALE);
            scaleSpring.SetTarget(1.0f);
            motionMode = MotionMode.PopoverIntro;
            card.VisualScale = new Vector2(POPOVER_START_SCALE);
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
        }
        else
        {
            motionMode = MotionMode.None;
            offsetYSpring.Snap(0.0f);
            scaleSpring.Snap(1.0f);
            opacitySpring.Snap(1.0f);
            card.VisualOffset = card.VisualOffset with { Y = 0.0f };
            card.VisualScale = Vector2.One;
            card.Opacity = 1.0f;
        }
    }

    protected override void Update(float dt)
    {
        base.Update(dt);

        if (motionMode != MotionMode.None)
        {
            float speed = MotionSpeed;
            if (!UIDrawList.Motion || speed <= 0.0f)
            {
                if (motionMode == MotionMode.Closing)
                {
                    motionMode = MotionMode.None;
                    Parent?.Remove(this);
                    return;
                }

                offsetYSpring.Snap(0.0f);
                scaleSpring.Snap(1.0f);
                opacitySpring.Snap(1.0f);
                card.VisualOffset = card.VisualOffset with { Y = 0.0f };
                card.VisualScale = Vector2.One;
                card.Opacity = 1.0f;
                motionMode = MotionMode.None;
            }
            else if (motionMode == MotionMode.SheetIntro)
            {
                bool movingOffset = offsetYSpring.Step(dt, response: SHEET_INTRO_TIME, dampingRatio: 1.0f, speedScale: speed, positionEpsilon: 0.1f);
                bool movingScale = scaleSpring.Step(dt, response: SHEET_INTRO_TIME, dampingRatio: 1.0f, speedScale: speed);
                bool movingOpacity = opacitySpring.Step(dt, response: SHEET_INTRO_TIME * 0.75f, dampingRatio: 1.0f, speedScale: speed, positionEpsilon: 0.004f);
                card.VisualOffset = card.VisualOffset with { Y = offsetYSpring.Value };
                card.VisualScale = new Vector2(scaleSpring.Value);
                card.Opacity = Math.Clamp(opacitySpring.Value, 0.0f, 1.0f);
                if (movingOffset || movingScale || movingOpacity)
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
                else
                    motionMode = MotionMode.None;
            }
            else if (motionMode == MotionMode.PopoverIntro)
            {
                bool movingScale = scaleSpring.Step(dt, response: POPOVER_INTRO_TIME, dampingRatio: 1.0f, speedScale: speed);
                card.VisualScale = new Vector2(scaleSpring.Value);
                if (movingScale)
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
                else
                    motionMode = MotionMode.None;
            }
            else if (motionMode == MotionMode.PaletteIntro)
            {
                bool movingScale = scaleSpring.Step(dt, UISpringPreset.Snappy, speed);
                bool movingOffset = offsetYSpring.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.1f);
                bool movingOpacity = opacitySpring.Step(dt, UISpringPreset.Snappy, speed, positionEpsilon: 0.004f);
                card.VisualScale = new Vector2(scaleSpring.Value);
                card.VisualOffset = card.VisualOffset with { Y = offsetYSpring.Value };
                card.Opacity = Math.Clamp(opacitySpring.Value, 0.0f, 1.0f);
                if (movingScale || movingOffset || movingOpacity)
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
                else
                    motionMode = MotionMode.None;
            }
            else if (motionMode == MotionMode.Closing)
            {
                bool movingScale = scaleSpring.Step(dt, response: CLOSE_SPRING_RESPONSE, dampingRatio: CLOSE_SPRING_DAMPING, speedScale: speed, positionEpsilon: 0.002f);
                bool movingOffset = offsetYSpring.Step(dt, response: CLOSE_SPRING_RESPONSE, dampingRatio: CLOSE_SPRING_DAMPING, speedScale: speed, positionEpsilon: 0.1f);
                bool movingOpacity = opacitySpring.Step(dt, response: CLOSE_SPRING_RESPONSE, dampingRatio: CLOSE_SPRING_DAMPING, speedScale: speed, positionEpsilon: 0.005f);
                card.VisualScale = new Vector2(scaleSpring.Value);
                card.VisualOffset = card.VisualOffset with { Y = offsetYSpring.Value };
                Opacity = Math.Clamp(opacitySpring.Value, 0.0f, 1.0f);
                if (movingScale || movingOffset || movingOpacity)
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
                else
                {
                    motionMode = MotionMode.None;
                    Parent?.Remove(this);
                    return;
                }
            }
        }

        if (shaking)
        {
            if (MotionTime(SHAKE_DURATION) <= 0.0f)
            {
                shaking = false;
                shakeElapsed = 0.0f;
                card.VisualOffset = card.VisualOffset with { X = 0.0f };
            }
            else
            {
                shakeElapsed += Math.Clamp(dt, 0.0f, 0.05f) * MotionSpeed;
                if (shakeElapsed >= SHAKE_DURATION)
                {
                    shaking = false;
                    shakeElapsed = 0.0f;
                    card.VisualOffset = card.VisualOffset with { X = 0.0f };
                }
                else
                {
                    float xOffset = 9.0f * MathF.Exp(-7.0f * shakeElapsed) * MathF.Sin(shakeElapsed * MathF.Tau * 3.5f);
                    card.VisualOffset = card.VisualOffset with { X = xOffset };
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
                }
            }
        }
    }

    protected override void Arrange(UIRect content)
    {
        if (placedAt is { } at)
        {
            Vector2 size = card.DesiredSize;
            float x = Math.Clamp(at.X, content.Min.X, MathF.Max(content.Min.X, content.Max.X - size.X));
            float top = at.Y - size.Y >= content.Min.Y ? at.Y : at.Y + placedLine + size.Y;
            top = Math.Clamp(top, MathF.Min(content.Max.Y, content.Min.Y + size.Y), content.Max.Y);
            card.Position = new Vector2(x - content.Min.X, top - content.Max.Y);
        }

        base.Arrange(content);
    }

    protected internal override void OnPointerDown(Vector2 point) => DismissOutside(point);

    private void DismissOutside(Vector2 point)
    {
        if (DismissOnOutsidePress && !card.Bounds.Contains(point))
        {
            CancelledOutside = true;
            Cancel();
        }
    }

    /// <summary>Whether the dialog was last cancelled by a press outside it rather than by escape, for a cancel that goes back only on escape.</summary>
    public bool CancelledOutside { get; private set; }

    /// <summary>Closes the dialog as if its last choice had been picked, which is what escape does.</summary>
    public void Cancel() => Pick(choices.Length - 1);

    /// <summary>Takes the dialog down without picking anything.</summary>
    public void Close()
    {
        if (Parent is not { } owner || closing)
            return;

        if (Module is { } module)
        {
            module.Compositor.CancelPointerWithin(this);
            var navigation = module.Navigation;
            if (navigation.Scope == this)
            {
                navigation.Scope = CanRestore(scopeBefore, module) ? scopeBefore : null;
                navigation.Select(CanRestore(selectedBefore, module) ? selectedBefore : null);
            }
        }

        // The keyboard let go of at once, a box of it typed into while it fades was typing into nothing, and back to what
        // had it before the dialog came up when that's still there
        if (Module is { } ownerModule && (ownerModule.Compositor.Focus is null || Contains(ownerModule.Compositor.Focus)))
            ownerModule.Compositor.Focus = CanRestore(focusBefore, ownerModule) && !Contains(focusBefore!) ? focusBefore : null;

        closing = true;
        shaking = false;
        InternalClosed?.Invoke();
        Closed?.Invoke();

        // Faded out and shrunk via continuous spring retargeting (preserving entrance velocity),
        // or detached immediately when motion is disabled.
        float time = MotionTime(CLOSE_TIME);
        if (UIDrawList.Motion && Module is not null && time > 0.0f)
        {
            Tweens.KillAll();
            card.Tweens.KillAll();

            if (motionMode == MotionMode.None)
            {
                scaleSpring.Snap(card.VisualScale.Y);
                offsetYSpring.Snap(card.VisualOffset.Y);
                opacitySpring.Snap(Math.Clamp(Opacity * card.Opacity, 0.0f, 1.0f));
            }
            else if (motionMode == MotionMode.PaletteIntro)
            {
                // Transfer card opacity onto the dialog root so opacitySpring keeps its current value & velocity.
                Opacity = Math.Clamp(card.Opacity, 0.0f, 1.0f);
            }
            else
            {
                opacitySpring.Snap(Math.Clamp(Opacity, 0.0f, 1.0f));
            }

            card.Opacity = 1.0f;
            scaleSpring.SetTarget(0.965f);
            offsetYSpring.SetTarget(IsSheet ? 14.0f : -6.0f);
            opacitySpring.SetTarget(0.0f);
            motionMode = MotionMode.Closing;
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
        }
        else
        {
            motionMode = MotionMode.None;
            owner.Remove(this);
        }
    }

    // Whether a component is inside the dialog
    private bool Contains(UIComponent component)
    {
        for (UIComponent? at = component; at is not null; at = at.Parent)
        {
            if (at == this)
                return true;
        }

        return false;
    }

    private static bool CanRestore(UIComponent? component, UIModule module) =>
        component is not null && component.Module == module && component.IsShownInHierarchy && component.EnabledInHierarchy;

    private void Pick(int index)
    {
        if (!IsOpen || !Buttons[index].EnabledInHierarchy)
            return;

        if (choices[index].Validate is { } validate && !validate())
            return;

        Close();
        choices[index].Picked?.Invoke();
    }

    protected override Vector2 Measure(UISkin skin)
    {
        // The text sizes are the skin's, scaled for a heading and a line of explanation
        title.TextScale = skin.TextScale * TITLE_SCALE;
        message.TextScale = skin.TextScale * TEXT_SCALE;

        return base.Measure(skin);
    }

    protected override void Paint(UIDrawList list)
    {
        // A skin without art for a panel gets a plain box instead, in whatever colour the skin has for one right
        // now, the skin can change under a dialog that is up (the one its theme is picked in, say)
        card.Color = list.Skin.TryGetRegion(card.Background, out _) ? null : list.Skin.Palette.Raised;

        // The card is what sits on glass, not the shade over everything else
        card.Glass = Glass ?? Module?.Compositor.PopupGlass;

        // On what every popup sits on, as round, with a luminous crystal rim on glass and deeper lift for attached sheets
        card.Radius = list.Skin.PopupRadius;
        card.Outline = card.Glass is not null
            ? (list.Skin.Palette.IsDark ? new Vector4(1.0f, 1.0f, 1.0f, 0.24f) : new Vector4(1.0f, 1.0f, 1.0f, 0.72f))
            : list.Skin.BorderColor;
        card.Lift = IsSheet ? 34.0f : 28.0f;

        base.Paint(list);
    }
}
