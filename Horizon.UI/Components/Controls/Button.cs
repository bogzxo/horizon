using System.Numerics;

using Horizon.Content;
using Horizon.Rendering;
using Horizon.HIDL.Runtime;
using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// A button with a text label. It is pressed by releasing the pointer on it after pressing it there.
/// Unless given a size it is as big as its art, or bigger if the label needs the room.
/// </summary>
public class Button : UIComponent
{
    // What the name of a style ends in when it has no body of its own.
    private const string FLAT_SUFFIX = "_flat";

    private string style = "button";
    private string pressedStyle = "button_pressed";
    private string hoverStyle = "button_hover";

    private IRuntimeValue? pressedHandler;

    public string Label { get; set; } = string.Empty;

    /// <summary>
    /// One of the icons every skin has (<see cref="UISymbols"/>, a Codicon by name, "save", "git-branch") in front of the
    /// label, or the whole of the button with no label. Empty for none.
    /// </summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>
    /// The colour of the icon alone, the label keeping the button's own, as a file's icon has the colour of its kind in a
    /// list of files. Null for the label's colour.
    /// </summary>
    public Vector4? IconColor { get; set; }

    /// <summary>The label's colour, or null to use the skin's.</summary>
    public Vector4? LabelColor { get; set; }

    /// <summary>
    /// Where on the button its icon and label sit, in the middle unless told. A grid of them (a toolbox) reads better
    /// from the left, their icons in a column, than each one centred on its own.
    /// </summary>
    public Origin Align { get; set; } = Origin.Center;

    // The icon and the label written as one text, made again only when either changes
    private string shownIcon = string.Empty, shownLabel = string.Empty, shown = string.Empty;
    private bool shownIconResolved;

    // The icon written on its own for a button whose icon has a colour of its own, made again only when the icon changes
    private string iconOf = string.Empty, iconWritten = string.Empty;

    /// <summary>The scale of the label, or zero to use the skin's.</summary>
    public float LabelScale { get; set; }

    /// <summary>
    /// The name of the skin region the button is drawn with. The regions named after it with
    /// "_pressed" and "_hover" on the end are used for those states, if the skin has them.
    /// </summary>
    public string Style
    {
        get => style;
        set
        {
            if (style == value)
                return;

            style = value;
            pressedStyle = value + "_pressed";
            hoverStyle = value + "_hover";
        }
    }

    /// <summary>
    /// Shows the button as the chosen one of a group, the way hovering does. For menus that are
    /// driven by a gamepad or the keyboard, where there is no pointer to hover with.
    /// A skin with a "selection" region has that drawn around the button as well, so the chosen one
    /// can be told from one the pointer just happens to be over.
    /// </summary>
    public bool Selected { get; set; }

    /// <summary>
    /// Whether it's the one to press, the default of a dialog, filled with the accent where the skin has no art for a
    /// button and labelled in whichever of the skin's text colours reads on that. Art skins draw it as they draw any.
    /// </summary>
    public bool Primary { get; set; }

    /// <summary>
    /// Whether what it does can't be taken back (Reset all, Don't save, Delete), filled with the skin's error red where
    /// the skin has no art for a button. A dialog never has the keyboard start on one.
    /// </summary>
    public bool Danger { get; set; }

    /// <summary>
    /// Semantic intent colour for this button (accent, success, warning, danger, info), resolved through <see cref="UISkin.ToneColor"/>.
    /// </summary>
    public UITone Tone { get; set; } = UITone.Neutral;

    /// <summary>
    /// Whether the button renders with a soft semantic tinted pill background and crisp hairline outline.
    /// </summary>
    public bool Tinted { get; set; }

    /// <summary>
    /// An edge of the button that gets a line in the accent colour while it is selected, the bar down the left of the
    /// view that is open in an activity bar, VS Code's. None for none, which is what a button comes as. In a layout
    /// <c>indicator: "left"</c>.
    /// </summary>
    public UIResize Indicator { get; set; }

    // How thick that line is
    private const float INDICATOR = 2.0f;

    /// <summary>
    /// Whether the button gives a little when something happens to it. A bump when it lights up
    /// (hovered or <see cref="Selected"/>) and a squeeze when it is pressed.
    /// </summary>
    public bool Animated { get; set; } = true;

    /// <summary>
    /// Suppresses the flat button's own static selected fill/border when an external matched-geometry pill
    /// (such as a sliding segmented control or mode switch) paints the active highlight behind the row.
    /// </summary>
    public bool SuppressSelectionFill { get; set; }

    // Whether the button was lit up on the last update, and whether there has been one yet.
    private bool wasLit, wasPressed, updated, buttonDroveScale;

    // Inline zero-allocation hover/click punch state (avoids allocating a TweenContext on first hover of every button).
    private bool punchActive;
    private float punchAmount, punchDuration, punchElapsed;
    private Vector2 punchStartScale;

    // Tactile press-hold squish and smooth label-sink springs (zero-allocation).
    private UISpring pressScaleSpring = new(1.0f);
    private UISpring pressDepthSpring = new(0.0f);

    /// <summary>Current tactile press-squish scale multiplier, exposed for tests.</summary>
    internal float PressScale => pressScaleSpring.Value;

    /// <summary>Current smooth press depth (0 resting, 1 pressed), exposed for tests.</summary>
    internal float PressDepth => pressDepthSpring.Value;

    // Self-invalidating leaf Measure(UISkin) cache keyed on written text, font, style, scale, skin, and padding.
    private string? measuredWritten;
    private string? measuredStyle;
    private UISkin? measuredSkin;
    private UIFont? measuredFont;
    private float measuredScale;
    private int measuredSkinsVersion = -1;
    private bool measuredSymbolsLoaded;
    private UIEdges measuredPadding;
    private Vector2 measuredSize;

    /// <summary>Called when the button is pressed.</summary>
    public Action? OnPressed { get; set; }

    public Button()
    { }

    public Button(string label)
    {
        Label = label;
    }

    protected override bool HitTestVisible => true;

    protected internal override bool Navigable => true;

    protected internal override void OnActivate() => OnClick();

    // Lit as the chosen one, by whoever set it or by a navigator standing on it
    private bool Chosen => Selected || IsSelected;

    /// <summary>
    /// Whether the pointer is on the button for the sake of how it is drawn. The pointer being over the button itself,
    /// for a button that has things on top of it (a card with a badge and a close button) the pointer being over any of them.
    /// </summary>
    protected virtual bool PointerLit => IsHovered;

    protected override bool ShowsAsChosen => Chosen;

    // The body, the marker of the chosen one and the label are counted as parts of their own, see Paint
    private const int BODY_PART = 0, MARKER_PART = 1, LABEL_PART = 2;

    /// <summary>What is written on the button, its icon as $(name) in front of its label when the icon exists.</summary>
    private string Written()
    {
        string label = Resolve(Label);
        if (Icon.Length == 0 || !UISymbols.TryGet(Icon, out _))
            return label;

        if (!ReferenceEquals(Icon, shownIcon) || !ReferenceEquals(label, shownLabel) || !shownIconResolved)
        {
            shownIcon = Icon;
            shownLabel = label;
            shownIconResolved = true;
            shown = label.Length > 0 ? $"$({Icon}) {label}" : $"$({Icon})";
        }

        return shown;
    }

    private UIEdges EffectivePadding(UISkin skin, bool hasArt, in UIRegion region) =>
        Padding != default ? Padding : (hasArt ? region.ContentOr(skin.ButtonPadding) : skin.ButtonPadding);

    protected override Vector2 Measure(UISkin skin)
    {
        string written = Written();
        float scale = LabelScale > 0.0f ? LabelScale : skin.TextScale;
        bool hasArt = skin.TryGetRegion(style, out var region);
        UIEdges padding = EffectivePadding(skin, hasArt, in region);
        if (ReferenceEquals(measuredWritten, written)
            && ReferenceEquals(measuredStyle, style)
            && ReferenceEquals(measuredSkin, skin)
            && ReferenceEquals(measuredFont, skin.Font)
            && measuredScale == scale
            && measuredSkinsVersion == UISkins.Version
            && measuredSymbolsLoaded == UISymbols.IsLoaded
            && measuredPadding == padding)
            return measuredSize;

        Vector2 label = skin.Font.Measure(written, scale);

        // Art that says where its label goes is given that much room around it, otherwise the skin decides.
        measuredWritten = written;
        measuredStyle = style;
        measuredSkin = skin;
        measuredFont = skin.Font;
        measuredScale = scale;
        measuredSkinsVersion = UISkins.Version;
        measuredSymbolsLoaded = UISymbols.IsLoaded;
        measuredPadding = padding;
        measuredSize = Vector2.Max(hasArt ? region.Size : Vector2.Zero, label + padding.Total);
        return measuredSize;
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;

        bool enabled = EnabledInHierarchy;
        bool down = enabled && IsPressed && IsHovered;
        bool hovered = enabled && (PointerLit || Chosen) && !down;
        Vector4 tint = enabled ? Vector4.One : skin.DisabledTint;

        // The hover box and the marker are quads that come and go, and counted along with the rest they pushed the
        // label a quad further on, so the frame between two ticks blended a letter with the hover box and the label
        // flashed white. In parts the count only shifts inside the part it happened in
        list.BeginPart(BODY_PART);

        // A state the skin has no art of its own for is drawn with the plain button's.
        bool stateArt = skin.TryGetRegion(down ? pressedStyle : hovered ? hoverStyle : style, out var region);
        bool hasArt = stateArt || skin.TryGetRegion(style, out region);
        bool primary = false;
        if (hasArt)
            list.NineSlice(region, Bounds, tint);
        else if (Primary || Danger)
        {
            if (enabled)
            {
                Vector4 accent = FillOf(skin);
                bool translucentHost = ResolveSurfaceContext(skin).Translucent;
                float alpha = translucentHost ? 0.94f : 1.0f;
                list.Box(Bounds, (down ? accent * 0.85f : hovered ? Vector4.Lerp(accent, Vector4.One, 0.12f) : accent) with { W = alpha });
            }
            else
            {
                // Drop disabled accent/danger fills to the neutral control surface so fill and label do not converge.
                list.Box(Bounds, skin.Tokens.ResolveSurface(UISurfaceRole.Control).Fill);
            }
            primary = true;
        }
        else
            PaintFlat(list, skin, down, hovered, enabled);

        // Art that has no look of its own for being lit gets a rim put around it
        bool flat = !hasArt;
        if (hovered && !stateArt && !flat)
        {
            list.Rect(Bounds.Shrink(new UIEdges(2.0f)), skin.HoverColor);
            list.Outline(Bounds, 2.0f, skin.HighlightColor);
        }

        // The marker of the chosen one sits one of its own pixels outside of the button.
        list.BeginPart(MARKER_PART);
        if (enabled && Chosen && skin.TryGetRegion(SELECTION_REGION, out var marker))
            list.NineSlice(marker, Bounds.Shrink(new UIEdges(-marker.Scale)), Vector4.One);

        // The edge of the chosen one marked in the text's colour, the pill under it says it's chosen and the accent is for
        // what's on
        if (enabled && Chosen && Indicator != UIResize.None)
        {
            UIRect at = Bounds;
            Vector4 accent = skin.TextColor with { W = 0.85f };
            if ((Indicator & UIResize.Left) != 0) list.Rect(new UIRect(at.Min, new Vector2(at.Min.X + INDICATOR, at.Max.Y)), accent);
            if ((Indicator & UIResize.Right) != 0) list.Rect(new UIRect(new Vector2(at.Max.X - INDICATOR, at.Min.Y), at.Max), accent);
            if ((Indicator & UIResize.Top) != 0) list.Rect(new UIRect(new Vector2(at.Min.X, at.Max.Y - INDICATOR), at.Max), accent);
            if ((Indicator & UIResize.Bottom) != 0) list.Rect(new UIRect(at.Min, new Vector2(at.Max.X, at.Min.Y + INDICATOR)), accent);
        }

        list.BeginPart(LABEL_PART);

        // The label is centred on what the padding leaves over, which is the face of the button when
        // the art has a lip or a shadow along one side. It sinks smoothly with the button press.
        UIRect area = Bounds.Shrink(EffectivePadding(skin, hasArt, in region));
        float pressSink = Animated && list.Moves && MotionSpeed > 0.0f
            ? Math.Clamp(pressDepthSpring.Value, 0.0f, 1.0f) * 2.0f
            : (down ? 2.0f : 0.0f);
        if (pressSink > 0.01f)
            area = new UIRect(area.Min - Vector2.UnitY * pressSink, area.Max - Vector2.UnitY * pressSink);
        float scale = LabelScale > 0.0f ? LabelScale : skin.TextScale;
        Vector4 disabledInk = !enabled && !hasArt ? DisabledLabel(skin, primary || !style.EndsWith(FLAT_SUFFIX) ? skin.Palette.Control : skin.Palette.Panel) : default;
        Vector4 colour;
        if (enabled)
            colour = LabelColor ?? (primary ? OnFill(skin, FillOf(skin)) : hasArt ? region.TextOr(skin.ControlTextColor) : skin.ControlTextColor);
        else if (hasArt)
            colour = (LabelColor ?? region.TextOr(skin.ControlTextColor)) * tint;
        else
            colour = disabledInk;
        string label = Resolve(Label);
        bool hasSymbol = Icon.Length > 0 && UISymbols.TryGet(Icon, out _);
        Vector4? effectiveIconColor = IconColor ?? (!primary && Tone != UITone.Neutral ? skin.ToneColor(Tone) : null);
        Vector4 iconTint = effectiveIconColor is { } explicitOrTone
            ? (enabled ? explicitOrTone : hasArt ? explicitOrTone * tint : disabledInk)
            : colour;

        if (hasSymbol && label.Length > 0 && iconTint != colour && Align is Origin.Left or Origin.Center or Origin.Right)
        {
            // The icon written on its own in its colour and the label after it, the two placed where the whole would be
            if (!ReferenceEquals(Icon, iconOf))
            {
                iconOf = Icon;
                iconWritten = $"$({Icon}) ";
            }
            string icon = iconWritten;
            float iconWidth = skin.Font.Measure(icon, scale).X;
            float whole = skin.Font.Measure(Written(), scale).X;
            float start = Align switch
            {
                Origin.Left => area.Min.X,
                Origin.Right => area.Max.X - whole,
                _ => area.Min.X + (area.Size.X - whole) * 0.5f
            };
            list.Text(icon, new UIRect(new Vector2(start, area.Min.Y), new Vector2(start + iconWidth, area.Max.Y)), Origin.Left, scale, iconTint);
            list.Text(label, new UIRect(new Vector2(start + iconWidth, area.Min.Y), area.Max with { X = MathF.Max(area.Max.X, start + iconWidth) }), Origin.Left, scale, colour);
        }
        else
            list.Text(Written(), area, Align, scale, hasSymbol && label.Length == 0 ? iconTint : colour);
        list.EndParts();
    }

    /// <summary>
    /// What it paints as a number, see Label.PaintVersion: a button that hasn't changed is taken as it was painted the tick
    /// before. Hovered, focused and enabled are put in by PaintTree, a moving icon (a spinner) says it can't be kept, and a
    /// bump or a squeeze moves it, which isn't kept either. Only a Button itself, one that's more paints what this can't see.
    /// </summary>
    protected override long PaintVersion => GetType() == typeof(Button) && pressDepthSpring.IsSettled ? ButtonPaintVersion() : -1;

    /// <summary>The button's own paint state hashed for <see cref="PaintVersion"/>, for subclasses that do not change <see cref="Paint"/>.</summary>
    protected long ButtonPaintVersion()
    {
        var hash = new HashCode();
        hash.Add(System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(Resolve(Label)));
        hash.Add(Icon);
        hash.Add(UISymbols.IsLoaded);
        hash.Add(IconColor);
        hash.Add(LabelColor);
        hash.Add(Align);
        hash.Add(LabelScale);
        hash.Add(style);
        hash.Add(Chosen);
        hash.Add(PointerLit);
        hash.Add(IsPressed);
        hash.Add(Primary);
        hash.Add(Danger);
        hash.Add(Tone);
        hash.Add(Tinted);
        hash.Add(Indicator);
        hash.Add(SuppressSelectionFill);
        return hash.ToHashCode() & 0x7FFFFFFF;
    }

    // The fill of a primary button, danger red when destructive, otherwise its semantic tone or the skin's accent.
    private Vector4 FillOf(UISkin skin) =>
        (Danger ? skin.ErrorColor : Tone != UITone.Neutral ? skin.ToneColor(Tone) : skin.AccentColor) with { W = 1.0f };

    // Whichever of the skin's text colours reads on that fill; on a bright accent or danger fill in a dark theme,
    // use the dark surface ink whenever neither light text reaches 4.5:1 and dark ink reads better.
    private static Vector4 OnFill(UISkin skin, Vector4 fill)
    {
        Vector4 best = UIPalette.Contrast(skin.BarTextColor, fill) >= UIPalette.Contrast(skin.TextColor, fill)
            ? skin.BarTextColor : skin.TextColor;
        Vector4 darkInk = skin.Palette.Field with { W = 1.0f };
        return UIPalette.Contrast(best, fill) < UIPalette.READS && UIPalette.Contrast(darkInk, fill) > UIPalette.Contrast(best, fill)
            ? darkInk : best;
    }

    // Quiet label for a disabled flat/filled button: full DimText (no double-fade), nudged towards the control text
    // only if a translucent or elevated control surface would pull contrast below 4.5:1.
    private static Vector4 DisabledLabel(UISkin skin, Vector4 surface)
    {
        Vector4 ground = surface with { W = 1.0f };
        Vector4 dim = skin.Palette.DimText;
        if (UIPalette.Contrast(dim, ground) >= UIPalette.READS)
            return dim;

        Vector4 target = skin.ControlTextColor with { W = 1.0f };
        Vector4 opaqueDim = Vector4.Lerp(ground, dim with { W = 1.0f }, dim.W);
        for (float share = 0.1f; share <= 1.0f; share += 0.1f)
        {
            Vector4 lifted = Vector4.Lerp(opaqueDim, target, share) with { W = 1.0f };
            if (UIPalette.Contrast(lifted, ground) >= UIPalette.READS)
                return lifted;
        }

        return target;
    }

    /// <summary>
    /// Helper method to draw the button for a skin that has no art for it. A box that darkens when it is held down,
    /// lights up under the pointer and gets a rim in the colour of the skin when it is the chosen one. Its edge is half
    /// the skin's hairline, a button is told from its panel by its fill the way a Mac's are, and a rim round every one
    /// of a grid of them made a cage of it.
    /// </summary>
    private void PaintFlat(UIDrawList list, UISkin skin, bool down, bool hovered, bool enabled)
    {
        bool chosen = Chosen && enabled;
        bool hasTone = Tone != UITone.Neutral;
        Vector4 toneColor = hasTone ? skin.ToneColor(Tone) : skin.AccentColor;

        // A style that calls itself flat has no body. It stays light unless chosen, tinted, hovered, or pressed.
        if (style.EndsWith(FLAT_SUFFIX))
        {
            if (!enabled)
                return;

            bool pointerHovered = PointerLit && !down;
            if (chosen && !SuppressSelectionFill)
            {
                list.Box(Bounds, toneColor with { W = pointerHovered || down ? 0.26f : 0.18f });
                list.Frame(Bounds, 1.0f, toneColor with { W = 0.45f });
            }
            else if (!chosen && Tinted)
            {
                PaintTintedPill(list, skin, pointerHovered, down);
            }
            else if (!chosen && (pointerHovered || down))
            {
                UIToneRecipe recipe = skin.Tokens.ResolveTone(Tone, tinted: false, hovered: pointerHovered, pressed: down);
                list.Box(Bounds, recipe.Fill);
            }

            return;
        }

        if (Tinted && enabled)
        {
            bool pointerHovered = PointerLit && !down;
            if (chosen)
            {
                list.Box(Bounds, toneColor with { W = pointerHovered || down ? 0.26f : 0.18f });
                list.Frame(Bounds, 1.0f, toneColor with { W = 0.45f });
            }
            else
            {
                PaintTintedPill(list, skin, pointerHovered, down);
            }
            return;
        }

        if (skin.SurfaceStyles is not null)
        {
            UISurfaceState state = !enabled ? UISurfaceState.Disabled
                : down ? UISurfaceState.Pressed
                : chosen ? UISurfaceState.Selected
                : hovered ? UISurfaceState.Hover
                : IsFocused ? UISurfaceState.Default : UISurfaceState.Normal;
            if (list.Surface(style, state, Bounds))
                return;
        }

        UISkinTokens tokens = skin.Tokens;
        UISurfaceRecipe controlRecipe = tokens.ResolveSurface(down && enabled ? UISurfaceRole.ControlPressed : UISurfaceRole.Control);
        list.Box(Bounds, enabled
            ? controlRecipe.Fill
            : controlRecipe.Fill with { W = controlRecipe.Fill.W * 0.7f });

        if (hovered && !down)
            list.Box(Bounds, tokens.ResolveSurface(UISurfaceRole.ControlHover).Fill);

        if (chosen)
            list.Frame(Bounds, tokens.Metrics.FocusRingWidth, skin.HighlightColor with { W = 0.8f });
        else if (controlRecipe.Border.W > 0.0f)
            list.Frame(Bounds, tokens.Metrics.BorderWidth, controlRecipe.Border * new Vector4(1.0f, 1.0f, 1.0f, enabled ? 0.5f : 0.35f));
    }

    private void PaintTintedPill(UIDrawList list, UISkin skin, bool pointerHovered, bool down)
    {
        UIToneRecipe recipe = skin.Tokens.ResolveTone(Tone, tinted: true, hovered: pointerHovered, pressed: down);
        list.Box(Bounds, recipe.Fill);
        list.Frame(Bounds, 1.0f, recipe.Border);
    }

    // How much of its give the compositor keeps (UICompositor.ButtonGive), all of it outside of one
    private float Give => Module?.Compositor.ButtonGive ?? 1.0f;

    private void StartPunch(float amount, float duration)
    {
        punchStartScale = VisualScale;
        punchAmount = amount;
        punchDuration = duration;
        punchElapsed = 0.0f;
        punchActive = duration > 0.0f;
    }

    protected override void Update(float dt)
    {
        float speed = MotionSpeed;
        float give = Give;
        bool lit = (PointerLit || Chosen) && EnabledInHierarchy;
        bool pressed = IsPressed && IsHovered && EnabledInHierarchy;

        // A button that is lit from the start hasn't changed, there is nothing to bump for.
        if (lit && !wasLit && updated && Animated && give > 0.0f && MotionTime(0.14f) is var duration and > 0.0f)
        {
            StartPunch(0.018f * give, duration);
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
        }

        float punchScale = 1.0f;
        bool animating = false;
        if (punchActive)
        {
            punchElapsed += dt;
            float d1 = punchDuration * 0.35f;
            float d2 = punchDuration * 0.65f;
            float peak = 1.0f + punchAmount;
            if (punchElapsed < d1 && d1 > 0.0f)
            {
                float t = Horizon.Core.Tweening.Ease.Apply(Horizon.Core.Tweening.Easing.OutQuad, punchElapsed / d1);
                punchScale = punchStartScale.X + (peak - punchStartScale.X) * t;
                animating = true;
            }
            else if (punchElapsed < punchDuration && d2 > 0.0f)
            {
                float t = Horizon.Core.Tweening.Ease.Apply(Horizon.Core.Tweening.Easing.OutCubic, (punchElapsed - d1) / d2);
                punchScale = peak + (1.0f - peak) * t;
                animating = true;
            }
            else
            {
                punchScale = 1.0f;
                punchActive = false;
            }
        }

        float targetPressScale = Animated && pressed && give > 0.0f ? 1.0f - 0.035f * give : 1.0f;
        float targetPressDepth = pressed ? 1.0f : 0.0f;
        if (!UIDrawList.Motion || speed <= 0.0f || !Animated)
        {
            pressScaleSpring.Snap(1.0f);
            pressDepthSpring.Snap(targetPressDepth);
        }
        else
        {
            pressScaleSpring.SetTarget(targetPressScale);
            pressDepthSpring.SetTarget(targetPressDepth);
            if (pressScaleSpring.Step(dt, UISpringPreset.Interactive, speed, positionEpsilon: 0.0008f))
                animating = true;
            if (pressDepthSpring.Step(dt, UISpringPreset.Interactive, speed, positionEpsilon: 0.005f))
                animating = true;
        }

        if (punchActive || !pressScaleSpring.IsSettled || pressScaleSpring.Value != 1.0f)
        {
            VisualScale = new Vector2(punchScale * pressScaleSpring.Value);
            buttonDroveScale = true;
        }
        else if (buttonDroveScale)
        {
            VisualScale = Vector2.One;
            buttonDroveScale = false;
        }

        if (animating)
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();

        wasLit = lit;
        wasPressed = pressed;
        updated = true;
    }

    protected internal override void OnClick()
    {
        if (!wasPressed && Animated && Give > 0.0f && MotionTime(0.2f) is var duration and > 0.0f)
        {
            StartPunch(-0.08f * Give, duration);
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
        }

        OnPressed?.Invoke();
        InvokeScript(pressedHandler);
    }

    // Tab gets to it, and Enter or space presses it the way a click does
    protected internal override bool TabStop => OnPressed is not null || pressedHandler is not null;

    protected internal override void OnTextInput(char character)
    {
        if (character is UIKeyboard.ENTER or ' ' && EnabledInHierarchy)
            OnClick();
    }

    protected override bool TrySetScriptProperty(string name, Horizon.HIDL.Runtime.IRuntimeValue value)
    {
        switch (name)
        {
            case "label": Label = Horizon.UI.Scripting.UIScript.ToText(value, name); return true;
            case "icon": Icon = Horizon.UI.Scripting.UIScript.ToText(value, name); return true;
            case "align": Align = Horizon.UI.Scripting.UIScript.ToEnum<Origin>(value, name); return true;
            case "lbl_scale": LabelScale = Horizon.UI.Scripting.UIScript.ToNumber(value, name); return true;
            case "style": Style = Horizon.UI.Scripting.UIScript.ToText(value, name); return true;
            case "selected": Selected = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "primary": Primary = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "danger": Danger = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "tone": Tone = Horizon.UI.Scripting.UIScript.ToEnum<UITone>(value, name); return true;
            case "tinted": Tinted = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "indicator": Indicator = Horizon.UI.Scripting.UIScript.ToEnum<UIResize>(value, name); return true;
            case "animated": Animated = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "spr_scale": Scale = Horizon.UI.Scripting.UIScript.ToVector2(value, name); return true;
            case "on_pressed":
            case "on_press":
                pressedHandler = value;
                return true;
            default: return base.TrySetScriptProperty(name, value);
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("label", () => Label, value => Label = value);
        Expose("icon", () => Icon, value => Icon = value);
        Expose("align", () => UIScript.FromEnum(Align), value => Align = UIScript.ToEnum<Origin>(value, "align"));
        Expose("lbl_scale", () => LabelScale, value => LabelScale = value);
        Expose("style", () => Style, value => Style = value);
        Expose("selected", () => Selected, value => Selected = value);
        Expose("primary", () => Primary, value => Primary = value);
        Expose("danger", () => Danger, value => Danger = value);
        Expose("tone", () => UIScript.FromEnum(Tone), value => Tone = UIScript.ToEnum<UITone>(value, "tone"));
        Expose("tinted", () => Tinted, value => Tinted = value);
        Expose("indicator", () => UIScript.FromEnum(Indicator), value => Indicator = UIScript.ToEnum<UIResize>(value, "indicator"));
        Expose("animated", () => Animated, value => Animated = value);

        // Scale used to be called spr_scale, and the handler could only be given as on_press up front.
        Expose("spr_scale", () => Scale, value => Scale = value);
        Expose("on_pressed", () => pressedHandler ?? Horizon.HIDL.Runtime.Values.Null, value => pressedHandler = value);
        Expose("on_press", () => pressedHandler ?? Horizon.HIDL.Runtime.Values.Null, value => pressedHandler = value);
    }
}
