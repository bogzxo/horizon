using System.Buffers;
using Horizon.Content;
using System.Numerics;

using Horizon.Graphics;
using Horizon.Rendering.Text;

namespace Horizon.UI.Drawing;

/// <summary>
/// Tells text how big the icons in it are. The skin does this for its font.
/// </summary>
internal interface IUIIconSource
{
    /// <summary>How tall icons are, as a multiple of the height of the line they are in.</summary>
    float IconScale { get; }

    /// <summary>The size of an icon's art in texels, false if there is no icon by that name.</summary>
    /// <param name="set">The set of icons the text is written in, empty for none.</param>
    /// <param name="lineTexels">How many texels of the art are as tall as a line. The height of the art, unless the icon says otherwise.</param>
    bool TryGetIconSize(ReadOnlySpan<char> name, ReadOnlySpan<char> set, out Vector2 texelSize, out float lineTexels);
}

/// <summary>
/// A font as the UI needs it, a distance field (see <see cref="DistanceFieldFont"/>) with enough around it to
/// measure text and to place its glyphs, kerning included.
/// Text can have icons in it, <c>[icon:name]</c> is replaced by the icon of that name (see
/// <see cref="Skinning.UISkin.TryGetIcon"/>), sized to sit in the line. A tag that names no icon is left as it is written.
/// <c>[icons:set]</c> draws nothing itself and has every icon after it in the text come from that set of the skin, so
/// <c>"[icons:playstation][icon:pad_a] pick"</c> shows whatever the skin says a PlayStation gamepad has for pad_a.
/// <c>$(name)</c> is one of the icons every skin has, see <see cref="UISymbols"/>.
/// </summary>
public sealed class UIFont
{
    private const string ICON_TAG = "[icon:";
    private const string ICON_SET_TAG = "[icons:";
    private const char ICON_TAG_END = ']';
    private static readonly SearchValues<char> MarkupChars = SearchValues.Create("$[");

    private readonly Dictionary<char, CharDefinition> glyphs;
    private readonly Dictionary<int, float> kerning;
    private readonly bool hasKerning;
    private readonly float spaceAdvance;
    private readonly CharDefinition fallbackGlyph;
    private readonly bool hasFallback;
    private readonly float fallbackAdvance;

    // The first couple of hundred characters (ASCII + Latin-1), which is nearly everything anybody ever writes, by
    // their number. Every character of every label is looked up three times a tick (measured, lined up, drawn) and
    // through the dictionary that was three hashes a letter to find the letter A where it has always been.
    // quickGlyphs/quickDrawable are pre-resolved including fallback/whitespace so Resolve for < QUICK is a single
    // direct array lookup; quickAdvance stores the already-resolved advance; asciiKerning caches ASCII < 128 pairs.
    private const int ASCII_COUNT = 128;
    private const int QUICK = 256;
    private readonly CharDefinition[] quickGlyphs = new CharDefinition[QUICK];
    private readonly bool[] quickKnown = new bool[QUICK];
    private readonly bool[] quickDrawable = new bool[QUICK];
    private readonly float[] quickAdvance = new float[QUICK];
    private readonly float[]? asciiKerning;

    /// <summary>The font itself, the field and its numbers.</summary>
    public DistanceFieldFont Field { get; }

    /// <summary>
    /// The font's outlines, for letters made at the size they're drawn (see <see cref="GlyphAtlas"/>), null for a bitmap
    /// font, which is drawn out of its field at every size.
    /// </summary>
    public GlyphOutlines? Outlines { get; }

    /// <summary>The glyph atlas, a distance field. Text takes its colour from whoever draws it.</summary>
    public Texture Texture => Field.Texture;

    /// <summary>The height of a line of text at scale 1, in pixels.</summary>
    public float LineHeight { get; }

    /// <summary>Whether any glyphs loaded for this font.</summary>
    public bool IsLoaded => Field.Glyphs.Count > 0;

    /// <summary>Whether the font has a glyph of its own for <paramref name="character"/> rather than substituting the fallback glyph.</summary>
    public bool HasGlyph(char character) => character < QUICK
        ? quickKnown[character] && (quickDrawable[character] || char.IsWhiteSpace(character))
        : glyphs.TryGetValue(character, out var glyph) && ((glyph.Size.X > 0 && glyph.Size.Y > 0) || char.IsWhiteSpace(character));

    /// <summary>How far down from the top of a line the letters sit, at scale 1, in pixels.</summary>
    public float Baseline { get; }

    /// <summary>
    /// How much wider every bold letter is than the plain one, at scale 1, in pixels. Its ink grows into the field by
    /// <see cref="BOLD_GROWTH"/> of the spread either side (BOLD_FLAG in sprites.slang), the letter is made room for.
    /// </summary>
    public float BoldAdvance { get; }

    /// <summary>How far a bold letter's edge goes out into the field, a share of the field's value at the edge. Must match sprites.slang.</summary>
    public const float BOLD_GROWTH = 0.2f;

    /// <summary>How far an italic letter leans, across for every unit up.</summary>
    public const float ITALIC_SLANT = 0.2f;

    /// <summary>
    /// How much the field changes from one texel of the atlas to the next on its way across an edge (half of it
    /// is the whole spread). Every glyph is drawn with this so the shader knows how wide a screen pixel is in the
    /// field without having to guess it from the pixel next door, see FIELD_FLAG in sprites.slang.
    /// </summary>
    internal float FieldSlope { get; }

    /// <summary>Who to ask about the icons in a text. Without one, tags are just text.</summary>
    internal IUIIconSource? Icons { get; set; }

    // The fonts made by Shared, by where they are from and their size
    private static readonly Dictionary<(string Path, int EmSize, bool Terminal), UIFont> shared = [];

    /// <summary>
    /// The characters a terminal's font is built with on top of Latin-1, the box drawing and the blocks every program
    /// with a screen of its own draws with (htop, lazygit, the HIDL ones), the shapes, the arrows, the dashes and quotes
    /// and braille for the graphs btop draws. What the font hasn't got is left out.
    /// </summary>
    public static readonly (int From, int To)[] TerminalCharacters =
        [(32, 126), (160, 255), (0x2010, 0x2027), (0x2030, 0x205E), (0x2190, 0x21FF), (0x2200, 0x22FF), (0x2300, 0x23FF), (0x2500, 0x259F), (0x25A0, 0x25FF), (0x2600, 0x26FF), (0x2800, 0x28FF)];

    /// <summary>
    /// A font that isn't any skin's, made the first time it is asked for and handed out again after, a code editor's
    /// font for code say. Where a texture can be made, which is the render thread or a tick. Null if it can't be read,
    /// which has been logged, and is tried again the next time.
    /// </summary>
    public static UIFont? Shared(string directory, string file, int emSize = DistanceFieldFont.DEFAULT_EM, bool terminal = false)
    {
        var key = (ContentFiles.CacheKey(Path.Combine(directory, file)), emSize, terminal);
        lock (shared)
        {
            // One whose field was freed after all (made before fonts were kept for everybody) is made again
            if (shared.TryGetValue(key, out UIFont? known) && known.Field.Texture.IsValid)
                return known;

            // Kept for good and handed to whoever asks next, so it is nobody's, least of all the scene that asked
            // first: made in its scope the field went with it and every later scene drew from a freed texture (Hex
            // asleep between uses lost its icons and its code font on waking)
            using var nobody = Horizon.Content.AssetScope.EnterGlobal();

            try
            {
                var made = new UIFont(directory, file, emSize, terminal ? TerminalCharacters : null);

                // A field that couldn't be built (no device yet, say) is handed back but not kept, so the next ask builds it
                if (!ReferenceEquals(made.Field.Texture, Horizon.Graphics.Texture.Invalid))
                    shared[key] = made;
                return made;
            }
            catch (Exception e)
            {
                Horizon.Logging.Log.Error($"[UIFont] '{Path.Combine(directory, file)}' couldn't be read: {e.Message}");
                return null;
            }
        }
    }

    /// <summary>
    /// Loads a font, TrueType or BMFont, as a distance field. Render thread.
    /// </summary>
    /// <param name="emSize">How many pixels to the em a TrueType font's metrics come out at, a scale of 1 draws it this big. A bitmap font is the size it was baked at.</param>
    /// <param name="characters">Which characters it is built with, Latin-1 when nobody says (<see cref="TerminalCharacters"/> for a terminal's).</param>
    public UIFont(string directory, string file, int emSize = DistanceFieldFont.DEFAULT_EM, (int From, int To)[]? characters = null)
    {
        Field = DistanceFieldFont.Load(directory, file, emSize, characters);
        Outlines = Field.Glyphs.Count > 0 ? GlyphOutlines.For(Path.Combine(directory, file)) : null;
        glyphs = Field.Glyphs;
        kerning = Field.Kerning;
        hasKerning = kerning.Count > 0;

        float tallest = 0.0f;
        foreach (var glyph in glyphs.Values)
            tallest = MathF.Max(tallest, glyph.Offset.Y + glyph.Size.Y);

        LineHeight = Field.LineHeight > 0 ? Field.LineHeight : tallest;
        Baseline = Field.Base > 0 ? MathF.Min(Field.Base, LineHeight) : LineHeight * 0.8f;

        // The field goes from the middle to nothing over the spread, so the edge moving by a share of the middle
        // moves it by that share of the spread, on both sides of every stroke
        BoldAdvance = Field.Spread * BOLD_GROWTH;

        // The spread is in the pixels the glyphs are measured in, the shader wants it in texels of the atlas, and
        // any glyph that has both sizes says how the two compare
        foreach (var glyph in glyphs.Values)
        {
            if (glyph.Size.X <= 0.0f || glyph.TexelSize.X <= 0.0f) continue;

            float spreadTexels = Field.Spread * glyph.TexelSize.X / glyph.Size.X;
            if (spreadTexels > 0.0f) FieldSlope = 0.5f / spreadTexels;
            break;
        }

        // Fonts are often exported without a glyph for the space, in which case any letter's advance
        // is a better guess than nothing ('n' being the traditional one).
        foreach (var (character, glyph) in glyphs)
        {
            if (character >= QUICK) continue;

            quickGlyphs[character] = glyph;
            quickKnown[character] = true;
        }

        spaceAdvance =
            glyphs.TryGetValue(' ', out var space) ? space.XAdvance
            : glyphs.TryGetValue('n', out var n) ? n.XAdvance
            : LineHeight * 0.5f;

        hasFallback = glyphs.TryGetValue('?', out fallbackGlyph);
        fallbackAdvance = hasFallback ? fallbackGlyph.XAdvance : spaceAdvance;

        for (int c = 0; c < QUICK; c++)
        {
            if (quickKnown[c])
            {
                quickAdvance[c] = quickGlyphs[c].XAdvance;
                quickDrawable[c] = quickGlyphs[c].Size.X > 0 && quickGlyphs[c].Size.Y > 0;
            }
            else if (hasFallback && !char.IsWhiteSpace((char)c))
            {
                quickGlyphs[c] = fallbackGlyph;
                quickAdvance[c] = fallbackAdvance;
                quickDrawable[c] = true;
            }
            else
            {
                quickGlyphs[c] = new CharDefinition { Id = (char)c, XAdvance = spaceAdvance };
                quickAdvance[c] = spaceAdvance;
                quickDrawable[c] = false;
            }
        }

        if (hasKerning)
        {
            float[] table = new float[ASCII_COUNT * ASCII_COUNT];
            foreach (var (pair, amount) in kerning)
            {
                int first = (pair >> 16) & 0xFFFF;
                int second = pair & 0xFFFF;
                if ((uint)first < ASCII_COUNT && (uint)second < ASCII_COUNT)
                    table[(first << 7) | second] = amount;
            }
            asciiKerning = table;
        }
    }

    /// <summary>How much nearer (or further) the second of two characters sits to the first than its advance says, at scale 1.</summary>
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
    internal float Kerning(char first, char second)
    {
        if (!hasKerning)
            return 0.0f;
        if ((first | second) < ASCII_COUNT && asciiKerning is { } table)
            return table[(first << 7) | second];
        return kerning.TryGetValue(DistanceFieldFont.KerningKey(first, second), out float kern) ? kern : 0.0f;
    }

    // Helper method to get a character's advance at scale 1 without copying the full CharDefinition struct
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
    internal float AdvanceOf(char character)
    {
        if (character < QUICK)
            return quickAdvance[character];

        if (glyphs.TryGetValue(character, out var glyph))
            return glyph.XAdvance;

        return !char.IsWhiteSpace(character) ? fallbackAdvance : spaceAdvance;
    }

    /// <summary>
    /// Finds what a character looks like. The glyph always says how far the character moves the pen,
    /// the result says whether there is anything to draw as well.
    /// </summary>
    internal bool Resolve(char character, out CharDefinition glyph)
    {
        if (character < QUICK)
        {
            glyph = quickGlyphs[character];
            return quickDrawable[character];
        }

        return ResolveDictionary(character, out glyph);
    }

    /// <summary>Dictionary-backed glyph resolution, used for characters outside the fast table and parity tests.</summary>
    internal bool ResolveDictionary(char character, out CharDefinition glyph)
    {
        if (glyphs.TryGetValue(character, out glyph))
            return glyph.Size.X > 0 && glyph.Size.Y > 0;

        if (hasFallback && !char.IsWhiteSpace(character))
        {
            glyph = fallbackGlyph;
            return true;
        }

        glyph = new CharDefinition { Id = character, XAdvance = spaceAdvance };
        return false;
    }

    /// <summary>
    /// Tests whether text starts with the tag of an icon that exists.
    /// </summary>
    /// <param name="name">The name of the icon.</param>
    /// <param name="length">How many characters the tag takes up.</param>
    /// <param name="size">How big the icon is in a line of text at <paramref name="scale"/>.</param>
    /// <param name="set">The set of icons the text is written in so far, empty for none.</param>
    internal bool TryReadIcon(ReadOnlySpan<char> text, float scale, ReadOnlySpan<char> set, out ReadOnlySpan<char> name, out int length, out Vector2 size)
    {
        name = default;
        length = 0;
        size = default;

        if (Icons is null || !text.StartsWith(ICON_TAG))
            return false;

        int end = text.IndexOf(ICON_TAG_END);
        if (end < 0)
            return false;

        name = text[ICON_TAG.Length..end];
        if (!Icons.TryGetIconSize(name, set, out Vector2 texelSize, out float lineTexels) || texelSize.Y <= 0.0f)
            return false;

        length = end + 1;
        size = IconSize(texelSize, lineTexels, scale);
        return true;
    }

    /// <summary>
    /// Tests whether text starts with a tag that says which set of icons the rest of it is written in.
    /// </summary>
    /// <param name="set">The name of the set.</param>
    /// <param name="length">How many characters the tag takes up, none of which are drawn.</param>
    internal bool TryReadIconSet(ReadOnlySpan<char> text, out ReadOnlySpan<char> set, out int length)
    {
        set = default;
        length = 0;

        if (Icons is null || !text.StartsWith(ICON_SET_TAG))
            return false;

        int end = text.IndexOf(ICON_TAG_END);
        if (end < 0)
            return false;

        set = text[ICON_SET_TAG.Length..end];
        length = end + 1;
        return true;
    }

    /// <summary>
    /// How big an icon is drawn in a line of text. Every icon in a line is the same height whatever the
    /// size of its art (the height of the line, times the skin's icon scale), and as wide as that makes it.
    /// Both in whole pixels, so its edges stay sharp.
    /// </summary>
    private Vector2 IconSize(Vector2 texelSize, float lineTexels, float scale)
    {
        float height = MathF.Max(1.0f, MathF.Round(LineHeight * scale * (Icons?.IconScale ?? 1.0f)));

        // Art that is shorter than what the icon says a line is comes out shorter, at the same scale as its taller mates
        float unit = height / MathF.Max(1.0f, lineTexels);
        return new Vector2(MathF.Max(1.0f, MathF.Round(texelSize.X * unit)), MathF.Max(1.0f, MathF.Round(texelSize.Y * unit)));
    }

    /// <summary>
    /// The size of the box a piece of text takes up. Lines are split on '\n'.
    /// </summary>
    /// <param name="markup">Whether <c>[icon:name]</c> tags are icons. Off for text somebody typed.</param>
    public Vector2 Measure(ReadOnlySpan<char> text, float scale, bool markup = true)
    {
        if (text.IsEmpty)
            return Vector2.Zero;

        // Fast path for plain text (or markup text containing no '$'/'[' delimiters)
        if (!markup || text.IndexOfAny(MarkupChars) < 0)
        {
            float plainWidest = 0.0f;
            float plainWidth = 0.0f;
            int plainLines = 1;
            float[] advances = quickAdvance;
            if (!hasKerning)
            {
                for (int i = 0; i < text.Length; i++)
                {
                    char character = text[i];
                    if (character == '\n')
                    {
                        plainWidest = MathF.Max(plainWidest, plainWidth);
                        plainWidth = 0.0f;
                        plainLines++;
                        continue;
                    }

                    plainWidth += (character < QUICK ? advances[character] : AdvanceOf(character)) * scale;
                }
            }
            else
            {
                float[]? kernTable = asciiKerning;
                int last = text.Length - 1;
                for (int i = 0; i < text.Length; i++)
                {
                    char character = text[i];
                    if (character == '\n')
                    {
                        plainWidest = MathF.Max(plainWidest, plainWidth);
                        plainWidth = 0.0f;
                        plainLines++;
                        continue;
                    }

                    plainWidth += (character < QUICK ? advances[character] : AdvanceOf(character)) * scale;
                    if (i < last)
                    {
                        char next = text[i + 1];
                        float kern = (character | next) < ASCII_COUNT && kernTable is not null
                            ? kernTable[(character << 7) | next]
                            : Kerning(character, next);
                        plainWidth += kern * scale;
                    }
                }
            }

            return new Vector2(MathF.Max(plainWidest, plainWidth), plainLines * LineHeight * scale);
        }

        // Counted in pixels at the scale asked for, as icons don't scale the way glyphs do.
        float widest = 0.0f;
        float width = 0.0f;
        int lines = 1;
        ReadOnlySpan<char> icons = default;

        for (int i = 0; i < text.Length; i++)
        {
            char character = text[i];

            if (character == '\n')
            {
                widest = MathF.Max(widest, width);
                width = 0.0f;
                lines++;
                continue;
            }

            if (markup && character == '$' && UISymbols.TryRead(text[i..], LineHeight * scale, out _, out int symbolLength, out float symbolWidth))
            {
                width += symbolWidth;
                i += symbolLength - 1;
                continue;
            }

            if (markup && character == ICON_TAG[0])
            {
                if (TryReadIconSet(text[i..], out var set, out int skipped))
                {
                    icons = set;
                    i += skipped - 1;
                    continue;
                }

                if (TryReadIcon(text[i..], scale, icons, out _, out int length, out Vector2 size))
                {
                    width += size.X;
                    i += length - 1;
                    continue;
                }
            }

            width += AdvanceOf(character) * scale;
            if (hasKerning && i + 1 < text.Length) width += Kerning(character, text[i + 1]) * scale;
        }

        return new Vector2(MathF.Max(widest, width), lines * LineHeight * scale);
    }

    /// <summary>
    /// How wide one line of text is in a style, a bold letter being wider than a plain one. Nothing in it is a line
    /// break. For whoever lays text out a piece at a time (<see cref="UIRichText"/>).
    /// </summary>
    /// <param name="icons">The set of icons the text is written in from the start, see <c>[icons:set]</c>.</param>
    public float MeasureLine(ReadOnlySpan<char> text, float scale, UITextStyle style, ReadOnlySpan<char> icons, bool markup = true)
    {
        if (text.IsEmpty)
            return 0.0f;

        float width = 0.0f;
        float bold = (style & UITextStyle.Bold) != 0 ? BoldAdvance * scale : 0.0f;

        // Tight ASCII fast-path when no markup delimiters are present, even when the font has kerning.
        if (!markup || text.IndexOfAny(MarkupChars) < 0)
        {
            float[] advances = quickAdvance;
            if (!hasKerning)
            {
                for (int i = 0; i < text.Length; i++)
                {
                    char c = text[i];
                    float adv = c < QUICK ? advances[c] : AdvanceOf(c);
                    width += adv * scale + bold;
                }
            }
            else
            {
                float[]? kernTable = asciiKerning;
                int last = text.Length - 1;
                for (int i = 0; i < text.Length; i++)
                {
                    char c = text[i];
                    float adv = c < QUICK ? advances[c] : AdvanceOf(c);
                    float kern = 0.0f;
                    if (i < last)
                    {
                        char next = text[i + 1];
                        kern = (c | next) < ASCII_COUNT && kernTable is not null
                            ? kernTable[(c << 7) | next]
                            : Kerning(c, next);
                    }
                    width += (adv + kern) * scale + bold;
                }
            }

            return width;
        }

        for (int at = 0; at < text.Length;)
        {
            int before = at;
            float advance = Advance(text, ref at, scale, ref icons, markup);

            // A step of one character is a letter, which gets fatter. A tag (an icon) is as wide as its art
            width += advance + (at - before == 1 ? bold : 0.0f);
        }

        return width;
    }

    /// <summary>
    /// Cuts text into lines no wider than a width, breaking between words. A word that is wider than the whole
    /// width on its own is broken wherever it has to be. A '\n' is a line of its own whatever the width.
    /// Nothing is allocated past the list growing, so a label can do this every update.
    /// </summary>
    /// <param name="lines">Where the lines go, each as where it starts in the text and how long it is. Emptied first.</param>
    /// <param name="markup">Whether <c>[icon:name]</c> tags are icons (one piece of a word, as wide as the icon).</param>
    public void Wrap(ReadOnlySpan<char> text, float scale, float maxWidth, List<(int Start, int Length)> lines, bool markup = true)
    {
        lines.Clear();
        if (text.IsEmpty)
            return;

        ReadOnlySpan<char> icons = default;

        int lineStart = 0;
        int lineEnd = 0;
        float lineWidth = 0.0f;
        int at = 0;

        while (at < text.Length)
        {
            // The gap in front of the next word, which is left out if the word starts a line
            float gapWidth = 0.0f;
            while (at < text.Length && text[at] != '\n' && char.IsWhiteSpace(text[at]))
                gapWidth += Advance(text, ref at, scale, ref icons, markup);

            // The end of the line, with or without a line break, and what was placed so far is the line
            if (at >= text.Length || text[at] == '\n')
            {
                lines.Add((lineStart, lineEnd - lineStart));

                if (at < text.Length)
                    at++;

                lineStart = lineEnd = at;
                lineWidth = 0.0f;
                continue;
            }

            int wordStart = at;
            float wordWidth = 0.0f;
            while (at < text.Length && text[at] != '\n' && !char.IsWhiteSpace(text[at]))
                wordWidth += Advance(text, ref at, scale, ref icons, markup);

            if (lineWidth > 0.0f && lineWidth + gapWidth + wordWidth > maxWidth)
            {
                // Doesn't fit after what is there, so it goes on a line of its own
                lines.Add((lineStart, lineEnd - lineStart));
                lineStart = wordStart;
                lineWidth = 0.0f;
            }

            if (lineWidth == 0.0f && wordWidth > maxWidth)
            {
                // Wider than a whole line by itself, so it is cut wherever it runs out of room
                int cut = wordStart;
                float cutWidth = 0.0f;
                ReadOnlySpan<char> cutIcons = icons;

                while (cut < at)
                {
                    int before = cut;
                    float advance = Advance(text, ref cut, scale, ref cutIcons, markup);

                    if (cutWidth > 0.0f && cutWidth + advance > maxWidth)
                    {
                        lines.Add((lineStart, before - lineStart));
                        lineStart = before;
                        cutWidth = 0.0f;
                    }

                    cutWidth += advance;
                }

                lineWidth = cutWidth;
                lineEnd = at;
                continue;
            }

            // Onto the line, with the gap in front of it if it isn't the first word there
            lineWidth += (lineWidth > 0.0f ? gapWidth : 0.0f) + wordWidth;
            lineEnd = at;
        }

        // Text that ends without a line break still has its last line
        if (lineEnd > lineStart || lines.Count == 0)
            lines.Add((lineStart, lineEnd - lineStart));

        KeepOffWidow(text, scale, maxWidth, lines, markup);
    }

    /// <summary>
    /// Helper method so the last line isn't one word on its own when the line over it can spare one. "Type a new name and
    /// press Enter to rename" and then "it" by itself. The word over it comes down when the two fit in the width, so the
    /// count of lines stays what it was.
    /// </summary>
    private void KeepOffWidow(ReadOnlySpan<char> text, float scale, float maxWidth, List<(int Start, int Length)> lines, bool markup)
    {
        if (lines.Count < 2)
            return;

        var (lastStart, lastLength) = lines[^1];
        var (overStart, overLength) = lines[^2];
        ReadOnlySpan<char> last = text.Slice(lastStart, lastLength);
        ReadOnlySpan<char> over = text.Slice(overStart, overLength);

        // Only a single word last, broken from the line over it at a space rather than by a line break or in the middle of a
        // word too long for a line, and a line over it with at least two words more so it isn't left with one either
        ReadOnlySpan<char> between = text[(overStart + overLength)..lastStart];
        if (last.Length == 0 || last.IndexOfAny(' ', '\t') >= 0 || between.Length == 0 || between.Contains('\n'))
            return;

        int cut = over.TrimEnd().LastIndexOf(' ');
        if (cut <= 0 || over[..cut].TrimEnd().IndexOf(' ') < 0)
            return;

        int moved = overStart + cut + 1;
        if (Measure(text[moved..(lastStart + lastLength)], scale, markup).X > maxWidth)
            return;

        lines[^2] = (overStart, over[..cut].TrimEnd().Length);
        lines[^1] = (moved, lastStart + lastLength - moved);
    }

    /// <summary>
    /// How wide the widest of a set of lines is, for the box wrapped text takes up.
    /// </summary>
    public Vector2 Measure(ReadOnlySpan<char> text, ReadOnlySpan<(int Start, int Length)> lines, float scale, bool markup = true)
    {
        float widest = 0.0f;
        foreach (var (start, length) in lines)
            widest = MathF.Max(widest, Measure(text.Slice(start, length), scale, markup).X);

        return new Vector2(widest, Math.Max(1, lines.Length) * LineHeight * scale);
    }

    /// <summary>
    /// Helper method to step over one piece of a text (a character, or a whole icon tag) and say how wide it is.
    /// A tag that only says which set of icons the text is written in is stepped over and is as wide as nothing.
    /// </summary>
    private float Advance(ReadOnlySpan<char> text, ref int at, float scale, ref ReadOnlySpan<char> icons, bool markup)
    {
        char character = text[at];

        if (markup && character == '$' && UISymbols.TryRead(text[at..], LineHeight * scale, out _, out int symbolLength, out float symbolWidth))
        {
            at += symbolLength;
            return symbolWidth;
        }

        if (markup && character == ICON_TAG[0])
        {
            if (TryReadIconSet(text[at..], out var set, out int skipped))
            {
                icons = set;
                at += skipped;
                return 0.0f;
            }

            if (TryReadIcon(text[at..], scale, icons, out _, out int length, out Vector2 size))
            {
                at += length;
                return size.X;
            }
        }

        float advance = AdvanceOf(character);
        at++;
        float kern = hasKerning && at < text.Length ? Kerning(character, text[at]) : 0.0f;
        return (advance + kern) * scale;
    }
}
