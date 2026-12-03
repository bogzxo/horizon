using System.Numerics;

using Horizon.UI.Scripting;

namespace Horizon.UI.Skinning;

/// <summary>
/// The colours a skin shows code in, one for every kind of thing the code is cut into (<see cref="SyntaxKind"/>), whatever the language.
/// A skin file sets them under syntax, and only the ones it wants different from these.
/// </summary>
public sealed partial class UISyntaxColors
{
    public Vector4 Name { get; set; } = new(0.84f, 0.87f, 0.93f, 1.0f);
    public Vector4 Keyword { get; set; } = new(0.78f, 0.57f, 0.95f, 1.0f);
    public Vector4 Property { get; set; } = new(0.49f, 0.78f, 0.98f, 1.0f);
    public Vector4 Call { get; set; } = new(0.98f, 0.82f, 0.48f, 1.0f);
    public Vector4 Text { get; set; } = new(0.62f, 0.86f, 0.55f, 1.0f);
    public Vector4 Number { get; set; } = new(0.98f, 0.63f, 0.47f, 1.0f);
    public Vector4 Comment { get; set; } = new(0.45f, 0.5f, 0.58f, 1.0f);
    public Vector4 Punctuation { get; set; } = new(0.6f, 0.65f, 0.74f, 1.0f);

    /// <summary>A directive, a line that starts with a #.</summary>
    public Vector4 Directive { get; set; } = new(0.95f, 0.55f, 0.75f, 1.0f);

    /// <summary>A name being made, after let, const or func, and a function's parameters.</summary>
    public Vector4 Declaration { get; set; } = new(0.55f, 0.88f, 1.0f, 1.0f);

    /// <summary>What the language comes with, print, include, math, vec, and the compositor.</summary>
    public Vector4 Builtin { get; set; } = new(0.95f, 0.72f, 0.42f, 1.0f);

    /// <summary>The kind of a component, the button of compositor.button.</summary>
    public Vector4 Type { get; set; } = new(0.38f, 0.85f, 0.72f, 1.0f);

    /// <summary>true, false, null, and the name a directive defines.</summary>
    public Vector4 Constant { get; set; } = new(0.45f, 0.65f, 1.0f, 1.0f);

    /// <summary>A text that is a key of a game's language, "@main_menu.quit".</summary>
    public Vector4 Reference { get; set; } = new(0.92f, 0.62f, 0.92f, 1.0f);

    /// <summary>An escape in a text.</summary>
    public Vector4 Escape { get; set; } = new(0.95f, 0.85f, 0.5f, 1.0f);

    /// <summary>The markup a label reads in a text, [b], $(save).</summary>
    public Vector4 Markup { get; set; } = new(0.47f, 0.68f, 0.47f, 1.0f);

    public Vector4 Operator { get; set; } = new(0.72f, 0.76f, 0.86f, 1.0f);

    /// <summary>The brackets by how deep they are, round and round, VS Code's gold, orchid and blue.</summary>
    public Vector4 Bracket1 { get; set; } = new(1.0f, 0.84f, 0.0f, 1.0f);
    public Vector4 Bracket2 { get; set; } = new(0.85f, 0.44f, 0.84f, 1.0f);
    public Vector4 Bracket3 { get; set; } = new(0.09f, 0.62f, 1.0f, 1.0f);

    /// <summary>The numbers down the side of a code view.</summary>
    public Vector4 LineNumber { get; set; } = new(0.34f, 0.38f, 0.46f, 1.0f);

    // Null until something sets it, and then the keywords' colour
    private Vector4? control;

    // Bitmask of base syntax keys explicitly set via Set(), so light themes that omit tokens get light-mode fallbacks
    private uint assigned;

    /// <summary>The keywords that send the code somewhere else, if, for, return. The other keywords' colour unless set.</summary>
    public Vector4 Control { get => control ?? Keyword; set => control = value; }

    /// <summary>
    /// The colours for code on a light field, deep where the defaults are bright, the flat skin's light theme is
    /// these. What a palette without colours of code of its own gets when its field is light.
    /// </summary>
    public static UISyntaxColors Light() => new()
    {
        Name = new(0.13f, 0.15f, 0.2f, 1.0f),
        Keyword = new(0.5f, 0.12f, 0.7f, 1.0f),
        Property = new(0.05f, 0.35f, 0.65f, 1.0f),
        Call = new(0.55f, 0.36f, 0.0f, 1.0f),
        Text = new(0.12f, 0.45f, 0.12f, 1.0f),
        Number = new(0.7f, 0.26f, 0.08f, 1.0f),
        Comment = new(0.38f, 0.41f, 0.46f, 1.0f),
        Punctuation = new(0.32f, 0.35f, 0.42f, 1.0f),
        LineNumber = new(0.55f, 0.58f, 0.63f, 1.0f),
        Directive = new(0.65f, 0.12f, 0.42f, 1.0f),
        Declaration = new(0.0f, 0.3f, 0.55f, 1.0f),
        Builtin = new(0.55f, 0.32f, 0.0f, 1.0f),
        Type = new(0.0f, 0.45f, 0.4f, 1.0f),
        Constant = new(0.0f, 0.28f, 0.75f, 1.0f),
        Reference = new(0.55f, 0.08f, 0.55f, 1.0f),
        Escape = new(0.52f, 0.36f, 0.0f, 1.0f),
        Markup = new(0.28f, 0.45f, 0.28f, 1.0f),
        Operator = new(0.28f, 0.31f, 0.38f, 1.0f),
        Bracket1 = new(0.54f, 0.38f, 0.0f, 1.0f),
        Bracket2 = new(0.55f, 0.15f, 0.55f, 1.0f),
        Bracket3 = new(0.0f, 0.36f, 0.75f, 1.0f)
    };

    /// <summary>
    /// Visual Studio's colours for code on its dark theme, the ones it has for C#. Visual Studio doesn't colour brackets
    /// by how deep they are, so all three are its punctuation.
    /// </summary>
    public static UISyntaxColors VisualStudioDark() => new()
    {
        Name = Rgb(0xDCDCDC),
        Keyword = Rgb(0x569CD6),
        Control = Rgb(0xD8A0DF),
        Property = Rgb(0xDCDCDC),
        Call = Rgb(0xDCDCAA),
        Text = Rgb(0xD69D85),
        Number = Rgb(0xB5CEA8),
        Comment = Rgb(0x57A64A),
        Punctuation = Rgb(0xB4B4B4),
        LineNumber = Rgb(0x2B91AF),
        Directive = Rgb(0x9B9B9B),
        Declaration = Rgb(0x9CDCFE),
        Builtin = Rgb(0x4EC9B0),
        Type = Rgb(0x4EC9B0),
        Constant = Rgb(0x569CD6),
        Reference = Rgb(0xD69D85),
        Escape = Rgb(0xFFD68F),
        Markup = Rgb(0xB4B4B4),
        Operator = Rgb(0xB4B4B4),
        Bracket1 = Rgb(0xB4B4B4),
        Bracket2 = Rgb(0xB4B4B4),
        Bracket3 = Rgb(0xB4B4B4),

        // What it tells apart by what a name is, its user types, locals and parameters
        Interface = Rgb(0xB8D7A3),
        Enum = Rgb(0xB8D7A3),
        TypeParameter = Rgb(0xB8D7A3),
        Struct = Rgb(0x86C691),
        Local = Rgb(0x9CDCFE),
        Parameter = Rgb(0x9CDCFE),
        EnumMember = Rgb(0xDCDCDC),
        NamedConstant = Rgb(0xDCDCDC)
    };

    /// <summary>Visual Studio's colours for code on its light theme, the ones it has for C#.</summary>
    public static UISyntaxColors VisualStudioLight() => new()
    {
        Name = Rgb(0x000000),
        Keyword = Rgb(0x0000FF),
        Control = Rgb(0x8F08C4),
        Property = Rgb(0x000000),
        Call = Rgb(0x74531F),
        Text = Rgb(0xA31515),
        Number = Rgb(0x000000),
        Comment = Rgb(0x008000),
        Punctuation = Rgb(0x000000),
        LineNumber = Rgb(0x2B91AF),
        Directive = Rgb(0x808080),
        Declaration = Rgb(0x1F377F),
        Builtin = Rgb(0x2B91AF),
        Type = Rgb(0x2B91AF),
        Constant = Rgb(0x0000FF),
        Reference = Rgb(0xA31515),
        Escape = Rgb(0xB776FB),
        Markup = Rgb(0x000000),
        Operator = Rgb(0x000000),
        Bracket1 = Rgb(0x000000),
        Bracket2 = Rgb(0x000000),
        Bracket3 = Rgb(0x000000),
        Local = Rgb(0x1F377F),
        Parameter = Rgb(0x1F377F),
        EnumMember = Rgb(0x000000),
        NamedConstant = Rgb(0x000000)
    };

    // A colour written the way a theme file writes it, 0xRRGGBB
    private static Vector4 Rgb(uint rgb) => new(((rgb >> 16) & 0xFF) / 255.0f, ((rgb >> 8) & 0xFF) / 255.0f, (rgb & 0xFF) / 255.0f, 1.0f);

    /// <summary>Sets a colour by the key a skin file writes it under, false for a key that isn't one.</summary>
    public bool Set(string key, Vector4 color)
    {
        switch (key)
        {
            case "name": Name = color; assigned |= 1u << 0; break;
            case "keyword": Keyword = color; assigned |= 1u << 1; break;
            case "property": Property = color; assigned |= 1u << 2; break;
            case "call": Call = color; assigned |= 1u << 3; break;
            case "text": Text = color; assigned |= 1u << 4; break;
            case "number": Number = color; assigned |= 1u << 5; break;
            case "comment": Comment = color; assigned |= 1u << 6; break;
            case "punctuation": Punctuation = color; assigned |= 1u << 7; break;
            case "line_number": LineNumber = color; assigned |= 1u << 8; break;
            case "directive": Directive = color; assigned |= 1u << 9; break;
            case "declaration": Declaration = color; assigned |= 1u << 10; break;
            case "builtin": Builtin = color; assigned |= 1u << 11; break;
            case "type": Type = color; assigned |= 1u << 12; break;
            case "constant": Constant = color; assigned |= 1u << 13; break;
            case "reference": Reference = color; assigned |= 1u << 14; break;
            case "escape": Escape = color; assigned |= 1u << 15; break;
            case "markup": Markup = color; assigned |= 1u << 16; break;
            case "operator": Operator = color; assigned |= 1u << 17; break;
            case "bracket1": Bracket1 = color; assigned |= 1u << 18; break;
            case "bracket2": Bracket2 = color; assigned |= 1u << 19; break;
            case "bracket3": Bracket3 = color; assigned |= 1u << 20; break;
            case "control": Control = color; assigned |= 1u << 21; break;
            default: return SetSemantic(key, color);
        }

        return true;
    }

    /// <summary>
    /// Replaces any syntax token not explicitly set by a theme with its accessible light-theme default,
    /// so partial light themes never inherit dark-mode pastel defaults.
    /// </summary>
    public void ApplyLightFallbacks()
    {
        UISyntaxColors light = Light();
        if ((assigned & (1u << 0)) == 0) Name = light.Name;
        if ((assigned & (1u << 1)) == 0) Keyword = light.Keyword;
        if ((assigned & (1u << 2)) == 0) Property = light.Property;
        if ((assigned & (1u << 3)) == 0) Call = light.Call;
        if ((assigned & (1u << 4)) == 0) Text = light.Text;
        if ((assigned & (1u << 5)) == 0) Number = light.Number;
        if ((assigned & (1u << 6)) == 0) Comment = light.Comment;
        if ((assigned & (1u << 7)) == 0) Punctuation = light.Punctuation;
        if ((assigned & (1u << 8)) == 0) LineNumber = light.LineNumber;
        if ((assigned & (1u << 9)) == 0) Directive = light.Directive;
        if ((assigned & (1u << 10)) == 0) Declaration = light.Declaration;
        if ((assigned & (1u << 11)) == 0) Builtin = light.Builtin;
        if ((assigned & (1u << 12)) == 0) Type = light.Type;
        if ((assigned & (1u << 13)) == 0) Constant = light.Constant;
        if ((assigned & (1u << 14)) == 0) Reference = light.Reference;
        if ((assigned & (1u << 15)) == 0) Escape = light.Escape;
        if ((assigned & (1u << 16)) == 0) Markup = light.Markup;
        if ((assigned & (1u << 17)) == 0) Operator = light.Operator;
        if ((assigned & (1u << 18)) == 0) Bracket1 = light.Bracket1;
        if ((assigned & (1u << 19)) == 0) Bracket2 = light.Bracket2;
        if ((assigned & (1u << 20)) == 0) Bracket3 = light.Bracket3;
    }

    /// <summary>Writes every colour into another set.</summary>
    /// <summary>A number that's another whenever any of the colours is, for what's painted with them.</summary>
    internal int Fingerprint()
    {
        var hash = new HashCode();
        hash.Add(Name); hash.Add(Keyword); hash.Add(Property); hash.Add(Call); hash.Add(Text); hash.Add(Number); hash.Add(Comment);
        hash.Add(Punctuation); hash.Add(LineNumber); hash.Add(Directive); hash.Add(Declaration); hash.Add(Builtin); hash.Add(Type);
        hash.Add(Constant); hash.Add(Reference); hash.Add(Escape); hash.Add(Markup); hash.Add(Operator);
        hash.Add(Bracket1); hash.Add(Bracket2); hash.Add(Bracket3); hash.Add(control);
        AddSemantic(ref hash);
        return hash.ToHashCode();
    }

    public void CopyTo(UISyntaxColors other)
    {
        other.Name = Name; other.Keyword = Keyword; other.Property = Property; other.Call = Call; other.Text = Text;
        other.Number = Number; other.Comment = Comment; other.Punctuation = Punctuation; other.LineNumber = LineNumber;
        other.Directive = Directive; other.Declaration = Declaration; other.Builtin = Builtin; other.Type = Type;
        other.Constant = Constant; other.Reference = Reference; other.Escape = Escape; other.Markup = Markup;
        other.Operator = Operator; other.Bracket1 = Bracket1; other.Bracket2 = Bracket2; other.Bracket3 = Bracket3;
        other.control = control;
        other.assigned = assigned;
        CopySemanticTo(other);
    }

    public Vector4 Of(SyntaxKind kind) => kind switch
    {
        SyntaxKind.Keyword => Keyword,
        SyntaxKind.Control => Control,
        SyntaxKind.Property => Property,
        SyntaxKind.Call => Call,
        SyntaxKind.Text => Text,
        SyntaxKind.Number => Number,
        SyntaxKind.Comment => Comment,
        SyntaxKind.Punctuation => Punctuation,
        SyntaxKind.Directive => Directive,
        SyntaxKind.Declaration => Declaration,
        SyntaxKind.Builtin => Builtin,
        SyntaxKind.Type => Type,
        SyntaxKind.Constant => Constant,
        SyntaxKind.Reference => Reference,
        SyntaxKind.Escape => Escape,
        SyntaxKind.Markup => Markup,
        SyntaxKind.Operator => Operator,
        SyntaxKind.Bracket1 => Bracket1,
        SyntaxKind.Bracket2 => Bracket2,
        SyntaxKind.Bracket3 => Bracket3,
        >= SyntaxKind.Class => OfSemantic(kind),
        _ => Name
    };
}
