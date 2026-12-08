using Horizon.Content;
using Horizon.Rendering;
using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// A piece of text. Sizes itself to fit unless told otherwise, lines are split on '\n'.
/// Told to <see cref="Wrap"/>, text that is wider than the label is broken between words into as many lines as
/// it takes, and the label is as tall as those. That wants a width to wrap to, a <see cref="UIComponent.Size"/>
/// with a width, or a <see cref="UIComponent.Fill"/> across. A label with neither is one line, wrap or no wrap.
/// <code>
/// let about = compositor.label({ size: vec(400, 0), wrap: true, align: "top_left", text: "..." });
/// </code>
/// Tags in square brackets style the text, <c>[b]bold[/b]</c>, <c>[i]italic[/i]</c>, <c>[color:#ff8040]</c> and
/// <c>[size:1.5]</c> with <c>[/color]</c> and <c>[/size]</c> to go back, <c>[reset]</c>, and the rest that
/// <see cref="UIRichText"/> lists. Told it is <see cref="Markdown"/> it reads that as well, headings, lists, quotes,
/// code and links (<see cref="OnLink"/> says when one is clicked).
/// <para>
/// Wrapped text runs round other components (<see cref="WrapAround"/>, <c>wrap_around: portrait</c> in a layout, or a
/// list of them) and round shapes put on screen (<see cref="WrapAreas"/>), a line cut short where one is in its way or
/// started after one at its left, the way a magazine runs a column round a picture. An image of a file goes by the
/// shape of what is drawn in it, anything else by its box. Lines that wrap round something go from the left of their
/// room whatever the alignment says.
/// </para>
/// </summary>
public class Label : UIComponent
{
    public string Text { get; set; } = string.Empty;

    /// <summary>The scale of the text, or zero to use the skin's.</summary>
    public float TextScale { get; set; }

    /// <summary>The colour of the text, or null to use the skin's.</summary>
    public Vector4? Color { get; set; }

    /// <summary>Semantic foreground ink role resolved dynamically from the live skin when <see cref="Color"/> is unset.</summary>
    public UIInkRole InkRole { get; set; } = UIInkRole.Default;

    /// <summary>
    /// Whether the text is in the skin's dim colour when it has no colour of its own, the one every quiet line of a theme
    /// is in (a heading of a side bar, a caption, a note). A layout says <c>dim: true</c> rather than a colour of its own
    /// that stays the same whatever the theme.
    /// </summary>
    public bool Dim { get; set; }

    /// <summary>Where the text goes when the label is bigger than it.</summary>
    public Origin Align { get; set; } = Origin.Center;

    /// <summary>
    /// Whether a line of plain text is written in bold, a heading of a side bar or a section without markdown for it. Text
    /// that wraps or is styled already goes its own way.
    /// </summary>
    public bool Bold { get; set; }

    /// <summary>
    /// Whether text that is wider than the label is broken into more lines rather than running off the edge.
    /// The label grows downwards for them unless it has a height of its own. See the class for what it wraps to.
    /// </summary>
    public bool Wrap { get; set; }

    /// <summary>
    /// Whether the text is markdown, **bold**, *italic*, `code`, # headings, - lists, > quotes, --- rules, links.
    /// Off unless asked, a * or a # in plain text is just that. The tags in square brackets work either way.
    /// </summary>
    public bool Markdown { get; set; }

    /// <summary>
    /// What a block of code in the markdown is coloured as when its fence doesn't say, "hidl" or "cs" the way a fence
    /// would put it, null for code in one colour. A fence that names a language always wins.
    /// </summary>
    public string? CodeLanguage { get; set; }

    /// <summary>
    /// Whether the markdown is laid out as a document to read, room between the lines, rules under the big headings,
    /// padded code. Off for the compact look the rest of the UI wants. See <see cref="UIRichText.Document"/>.
    /// </summary>
    public bool Document { get; set; }

    /// <summary>The font code in the markdown is written in, a monospace one, null for the skin's.</summary>
    public UIFont? CodeFont { get; set; }

    /// <summary>The text as it was laid out with its styles the last time, what a test looks into to see how it came out.</summary>
    public UIRichText RichText => rich;

    /// <summary>Called with where a link of the markdown goes when it is clicked, <c>[the words](where)</c>.</summary>
    public Action<string>? OnLink { get; set; }

    /// <summary>
    /// The components wrapped text runs round, where they were laid out last (so a tick behind, like the width it
    /// wraps to), by their <see cref="UIComponent.WrapShape"/>. Only while <see cref="Wrap"/> is on.
    /// </summary>
    public List<UIComponent> WrapAround { get; } = [];

    /// <summary>Shapes wrapped text runs round, in the module's space where they are on screen. Only while <see cref="Wrap"/> is on.</summary>
    public List<UIWrapArea> WrapAreas { get; } = [];

    // What the text is wrapping round this time, where the label was when it was worked out, and the room of a line
    private readonly List<UIWrapArea> shapesNow = [];
    private UIRect shapedBounds;
    private float shapedWidth;
    private UIRichText.Room? roomOf;
    private static readonly UIWrapShape WholeBox = UIWrapShape.Box();

    // How the text was lined up the last time it was drawn, the left of its room for text that wraps round something
    private Origin paintedAlign = Origin.Center;

    // The text laid out with its styles, for text that has any (see UsesRichText), and which text that was decided for
    private readonly UIRichText rich = new();
    private string? richDecidedFor;
    private bool hasTags;

    // Whether the text was laid out with its styles the last time it was measured
    private bool drawnRich;

    // The lines the text was last cut into, and what it was cut for, so it is only cut again when any of that changes
    private readonly List<(int Start, int Length)> lines = [];
    private string? wrappedText;
    private UIFont? wrappedFont;
    private float wrappedScale, wrappedWidth;

    // How big a text that doesn't wrap came out, measured again only once the text, its size, skin or font is another
    private string? measuredText;
    private float measuredScale;
    private UISkin? measuredSkin;
    private UIFont? measuredFont;
    private int measuredSkinsVersion = -1;
    private bool measuredBoldProp, measuredBold;
    private Vector2 measuredSize;

    // Whether the lines are what the text is drawn as right now
    private bool wrapped;

    // The width it filled across and wrapped to when it was last measured, -1 when it doesn't wrap to what it's given
    private float measuredFill = -1.0f;

    public Label()
    { }

    public Label(string text)
    {
        Text = text;
    }

    /// <summary>How many lines the text is drawn as, once it has been laid out.</summary>
    public int LineCount => drawnRich ? rich.LineCount : wrapped ? lines.Count : 1 + Text.AsSpan().Count('\n');

    /// <summary>
    /// Helper method to say whether text is laid out with its styles, which is markdown or a style tag in it. Plain
    /// text goes the way it always went. Decided once for every text it is given, not every tick.
    /// </summary>
    private bool UsesRichText(string text)
    {
        if (!ReferenceEquals(text, richDecidedFor))
        {
            richDecidedFor = text;
            hasTags = UIRichText.HasTags(text);
        }

        return Markdown || hasTags;
    }

    // A label with a link in it takes the pointer, for the link
    protected override bool HitTestVisible => drawnRich && OnLink is not null && rich.HasLinks;

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (OnLink is null || !drawnRich || !Bounds.Contains(point) || Module?.Compositor.Skin is null)
            return;

        ReadOnlySpan<char> link = rich.LinkAt(point, Bounds, paintedAlign);
        if (!link.IsEmpty)
            OnLink(link.ToString());
    }

    private float ScaleOf(UISkin skin) => TextScale > 0.0f ? TextScale : skin.TextScale;

    /// <summary>
    /// Helper method to work out how wide there is to wrap to. The label's own width if it has one, or the width it was
    /// given last time if it fills across (which is a step behind, and catches up on the next layout). Nothing otherwise.
    /// </summary>
    private float WrapWidth()
    {
        float paddingX = Padding.Total.X;
        if (Size.X > 0.0f)
            return MathF.Max(0.0f, Size.X - paddingX);

        return (Fill & UIFill.Horizontal) != 0 ? MathF.Max(0.0f, Bounds.Width - paddingX) : 0.0f;
    }

    private UIEdges measuredPadding;

    /// <summary>Optional single-line ellipsis truncation mode when <see cref="Wrap"/> is false and text exceeds <see cref="TextBounds"/> width.</summary>
    public UITextTrimming Trim { get; set; }

    /// <summary>When true and <see cref="Trim"/> truncates the text, sets <see cref="UIComponent.Tooltip"/> to the full text (and clears it when it fits).</summary>
    public bool AutoTooltipWhenTrimmed { get; set; }

    private string? trimmedSource, trimmedResult;
    private UIFont? trimmedFont;
    private float trimmedScale, trimmedWidth;
    private UITextTrimming trimmedMode;
    private bool trimmedBold;

    private string TrimmedText(UIFont font, string text, float scale, float maxWidth, bool bold)
    {
        if (Trim == UITextTrimming.None || maxWidth <= 0.0f || text.Length == 0 || text.Contains('\n'))
        {
            if (AutoTooltipWhenTrimmed && Tooltip.Length > 0)
                Tooltip = string.Empty;
            return text;
        }

        if (ReferenceEquals(trimmedSource, text) && trimmedFont == font && trimmedScale == scale
            && MathF.Abs(trimmedWidth - maxWidth) < 0.25f && trimmedMode == Trim && trimmedBold == bold
            && trimmedResult is not null)
            return trimmedResult;

        string fitted = UITextTrim.Fit(font, text, scale, maxWidth, Trim, bold);
        (trimmedSource, trimmedFont, trimmedScale, trimmedWidth, trimmedMode, trimmedBold, trimmedResult) =
            (text, font, scale, maxWidth, Trim, bold, fitted);

        if (AutoTooltipWhenTrimmed)
            Tooltip = ReferenceEquals(fitted, text) ? string.Empty : text;

        return fitted;
    }

    protected override Vector2 Measure(UISkin skin)
    {
        float scale = ScaleOf(skin);
        string text = Resolve(Text);

        // Self-invalidating leaf Measure cache for the common plain, non-wrapping label path.
        if (!Wrap && !Markdown && ReferenceEquals(text, measuredText) && measuredScale == scale
            && ReferenceEquals(measuredSkin, skin) && ReferenceEquals(measuredFont, skin.Font)
            && measuredSkinsVersion == UISkins.Version && measuredBoldProp == Bold
            && measuredPadding == Padding
            && ReferenceEquals(text, richDecidedFor) && !hasTags)
        {
            measuredFill = -1.0f;
            drawnRich = false;
            paintedAlign = Align;
            wrapped = false;
            return measuredSize;
        }

        float width = Wrap ? WrapWidth() : 0.0f;
        measuredFill = Wrap && Size.X <= 0.0f && (Fill & UIFill.Horizontal) != 0 ? width : -1.0f;

        // Styled text lays itself out, and is as wide as it was told to wrap to when it was. So does text that wraps
        // round something, every line has a room of its own then
        int shapes = width > 0.0f && (WrapAreas.Count > 0 || WrapAround.Count > 0) ? PlaceShapes(width) : 0;
        drawnRich = shapes != 0 || UsesRichText(text);
        paintedAlign = shapes != 0 ? Origin.TopLeft : Align;
        if (drawnRich)
        {
            rich.CodeLanguage = CodeLanguage;
            rich.Document = Document;
            rich.CodeFont = CodeFont;
            rich.Build(text, skin.Font, scale, width, Markdown, shapes != 0 ? roomOf ??= RoomAt : null, shapes);
            wrapped = false;
            return new Vector2(width > 0.0f ? width : rich.Width, rich.Height) + Padding.Total;
        }

        wrapped = width > 0.0f;
        if (!wrapped)
        {
            // Measured every tick it was a walk along every letter of every label for the size it was the tick before
            if (!ReferenceEquals(measuredText, text) || measuredScale != scale || !ReferenceEquals(measuredSkin, skin)
                || !ReferenceEquals(measuredFont, skin.Font) || measuredSkinsVersion != UISkins.Version
                || measuredBoldProp != Bold || measuredPadding != Padding)
            {
                bool bold = Bold && !text.Contains('\n');
                Vector2 raw = bold
                    ? new Vector2(skin.Font.MeasureLine(text, scale, UITextStyle.Bold, default), skin.Font.LineHeight * scale)
                    : skin.Font.Measure(text, scale);
                measuredSize = raw + Padding.Total;
                (measuredText, measuredScale, measuredSkin, measuredFont, measuredSkinsVersion, measuredBoldProp, measuredBold, measuredPadding) =
                    (text, scale, skin, skin.Font, UISkins.Version, Bold, bold, Padding);
            }

            return measuredSize;
        }

        // Only cut again when the text, its size or the room has changed. The text is a string, the same one is the same text
        if (!ReferenceEquals(wrappedText, text) || wrappedFont != skin.Font || wrappedScale != scale || wrappedWidth != width)
        {
            skin.Font.Wrap(text, scale, width, lines);
            (wrappedText, wrappedFont, wrappedScale, wrappedWidth) = (text, skin.Font, scale, width);
        }

        // As wide as it was told to be, which is what it was wrapped to, and as tall as its lines. Only the height of the
        // lines is wanted, it was worked out by measuring every letter of every line again each layout
        return new Vector2(width, Math.Max(1, lines.Count) * skin.Font.LineHeight * scale) + Padding.Total;
    }

    /// <summary>
    /// Handed another width than it wrapped to, a label just made or one whose parent was resized, it has the module lay
    /// out again this frame, where it would have shown a frame wrapped to the old width (or not at all) first. Dragging
    /// a side bar of them flashed every row between the two on every step.
    /// </summary>
    protected override void Arrange(UIRect content)
    {
        base.Arrange(content);
        if (measuredFill >= 0.0f && MathF.Abs(MathF.Max(0.0f, Bounds.Width - Padding.Total.X) - measuredFill) > 0.5f)
            Module?.NoteLayoutStale();
    }

    // Where everything the text wraps round is, as a number that is something else whenever any of it moves, 0 for nothing
    private int PlaceShapes(float width)
    {
        shapesNow.Clear();
        foreach (UIWrapArea area in WrapAreas)
            shapesNow.Add(area);
        foreach (UIComponent other in WrapAround)
        {
            if (other.Visible && !other.Bounds.IsEmpty)
                shapesNow.Add(new UIWrapArea(other.WrapShape ?? WholeBox, other.Bounds));
        }

        if (shapesNow.Count == 0)
            return 0;

        shapedBounds = Bounds;
        shapedWidth = width;

        var hash = new HashCode();
        hash.Add(Bounds.Min.X);
        hash.Add(Bounds.Max.Y);
        hash.Add(width);
        foreach (UIWrapArea area in shapesNow)
        {
            hash.Add(area.Shape);
            hash.Add(area.Bounds);
        }

        return hash.ToHashCode() | 1;
    }

    // The room of a line of the text, its top down from the top of the label, with what it wraps round taken out
    private void RoomAt(float top, float height, out float left, out float right)
    {
        float lineTop = shapedBounds.Max.Y - top, lineBottom = lineTop - height;
        float from = shapedBounds.Min.X, to = from + shapedWidth;
        float gap = height * 0.4f;

        foreach (UIWrapArea area in shapesNow)
        {
            if (!area.Shape.Across(area.Bounds, lineBottom, lineTop, out float shapeFrom, out float shapeTo, area.Margin) || shapeTo <= from || shapeFrom >= to)
                continue;

            // Room before it, the line stops there. None worth having, the line starts after it
            if (shapeFrom - gap - from >= height * 5.0f)
                to = MathF.Min(to, shapeFrom - gap);
            else
                from = MathF.Max(from, shapeTo + gap);
        }

        left = from - shapedBounds.Min.X;
        right = to - shapedBounds.Min.X;
    }

    /// <summary>
    /// What it paints, as a number, so that a label that hasn't changed is taken as it was painted the tick before and not
    /// laid out letter by letter again (see UIComponent.PaintVersion). Where it is, the skin, the font and the clip are the
    /// list's to say. With agents' chats streaming every label of every chat was painted again every tick, a quarter of a
    /// core on a Mac. Only a Label itself: one that's something more paints what this doesn't know about.
    /// </summary>
    protected override long PaintVersion => GetType() == typeof(Label) ? LabelPaintVersion() : -1;

    /// <summary>The label's own paint state hashed for <see cref="PaintVersion"/>, for subclasses that combine it with their own state.</summary>
    protected long LabelPaintVersion()
    {
        var hash = new HashCode();
        hash.Add(System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(Resolve(Text)));
        hash.Add(TextScale);
        hash.Add(Color);
        hash.Add(Dim);
        hash.Add(InkRole);
        hash.Add(Align);
        hash.Add(Bold);
        hash.Add(Padding);
        hash.Add(Trim);
        hash.Add(drawnRich);
        hash.Add(paintedAlign);
        hash.Add(wrapped);
        if (drawnRich)
            hash.Add(rich.Builds);
        else if (wrapped)
        {
            hash.Add(wrappedWidth);
            hash.Add(wrappedScale);
            hash.Add(lines.Count);
        }

        return hash.ToHashCode() & 0x7FFFFFFF;
    }

    /// <summary>The text's area, overridable by labels that reserve space for disclosure or selection marks.</summary>
    protected virtual UIRect TextBounds => Padding != default ? Bounds.Shrink(Padding) : Bounds;

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        Vector4 color = Color ?? (InkRole != UIInkRole.Default ? skin.Tokens.ResolveInk(InkRole) : (Dim ? skin.DimTextColor : skin.TextColor));
        string text = Resolve(Text);
        UIRect textBounds = TextBounds;

        if (drawnRich)
        {
            rich.Paint(list, textBounds, paintedAlign, color);
            return;
        }

        float scale = ScaleOf(skin);
        if (wrapped)
            list.Text(text, System.Runtime.InteropServices.CollectionsMarshal.AsSpan(lines), textBounds, Align, scale, color);
        else if (Bold && !text.Contains('\n'))
        {
            string shown = TrimmedText(skin.Font, text, scale, textBounds.Width, bold: true);
            // Placed the way a plain line is in its box, by its bold width
            Vector2 size = ReferenceEquals(shown, text) && ReferenceEquals(measuredText, text) && measuredScale == scale
                && measuredFont == skin.Font && measuredBold && measuredPadding == Padding
                ? measuredSize - Padding.Total
                : new Vector2(skin.Font.MeasureLine(shown, scale, UITextStyle.Bold, default), skin.Font.LineHeight * scale);
            Vector2 center = textBounds.PointAt(Align) - Align.ToVector() * size;
            list.Text(shown, center + new Vector2(-0.5f, 0.5f) * size, scale, color, true, UITextStyle.Bold, default);
        }
        else
        {
            string shown = TrimmedText(skin.Font, text, scale, textBounds.Width, bold: false);
            list.Text(shown, textBounds, Align, scale, color);
        }
    }

    protected override bool TrySetScriptProperty(string name, Horizon.HIDL.Runtime.IRuntimeValue value)
    {
        switch (name)
        {
            case "text": Text = Horizon.UI.Scripting.UIScript.ToText(value, name); return true;
            case "text_scale": TextScale = Horizon.UI.Scripting.UIScript.ToNumber(value, name); return true;
            case "bold": Bold = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "color": Color = Horizon.UI.Scripting.UIScript.ToColor(value, name); return true;
            case "dim": Dim = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "ink_role": InkRole = Horizon.UI.Scripting.UIScript.ToEnum<UIInkRole>(value, name); return true;
            case "wrap": Wrap = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "markdown": Markdown = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "code_language":
            {
                string lang = Horizon.UI.Scripting.UIScript.ToText(value, name);
                CodeLanguage = string.IsNullOrWhiteSpace(lang) ? null : lang;
                return true;
            }
            case "wrap_around":
            {
                WrapAround.Clear();
                if (value is Horizon.HIDL.Runtime.ListValue { Items: { } items })
                {
                    foreach (var item in items)
                        WrapAround.Add(FromScript(item) ?? throw new Exception("wrap_around has to be components."));
                }
                else if (value is not Horizon.HIDL.Runtime.NullValue)
                {
                    WrapAround.Add(FromScript(value) ?? throw new Exception("wrap_around has to be a component or a list of them."));
                }
                return true;
            }
            case "align": Align = Horizon.UI.Scripting.UIScript.ToEnum<Origin>(value, name); return true;
            default: return base.TrySetScriptProperty(name, value);
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("text", () => Text, value => Text = value);
        Expose("text_scale", () => TextScale, value => TextScale = value);
        Expose("bold", () => Bold, value => Bold = value);
        Expose("color", () => Color ?? Vector4.Zero, value => Color = value);
        Expose("dim", () => Dim, value => Dim = value);
        Expose("ink_role", () => UIScript.FromEnum(InkRole), value => InkRole = UIScript.ToEnum<UIInkRole>(value, "ink_role"));
        Expose("wrap", () => Wrap, value => Wrap = value);
        Expose("markdown", () => Markdown, value => Markdown = value);
        Expose("code_language", () => CodeLanguage ?? string.Empty, value => CodeLanguage = string.IsNullOrWhiteSpace(value) ? null : value);
        Expose(
            "wrap_around",
            () => new Horizon.HIDL.Runtime.ListValue([.. WrapAround.Select(other => other.ScriptValue)]),
            value =>
            {
                // One component or a list of them
                WrapAround.Clear();
                if (value is Horizon.HIDL.Runtime.ListValue { Items: { } items })
                {
                    foreach (var item in items)
                        WrapAround.Add(FromScript(item) ?? throw new Exception("wrap_around has to be components."));
                }
                else if (value is not Horizon.HIDL.Runtime.NullValue)
                {
                    WrapAround.Add(FromScript(value) ?? throw new Exception("wrap_around has to be a component or a list of them."));
                }
            });
        Expose(
            "align",
            () => UIScript.FromEnum(Align),
            value => Align = UIScript.ToEnum<Origin>(value, "align"));
    }
}
