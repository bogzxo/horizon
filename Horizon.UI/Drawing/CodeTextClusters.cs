using System.Collections.Concurrent;
using System.Globalization;
using System.Text;

using Horizon.Rendering.Text;

namespace Horizon.UI.Drawing;

internal static class CodeTextClusters
{
    private static readonly ConcurrentDictionary<string, char> compositions = new(StringComparer.Ordinal);

    internal static int Length(ReadOnlySpan<char> text) =>
        text.Length <= 1 || (text[0] | text[1]) < 128 ? Math.Min(text.Length, 1) : StringInfo.GetNextTextElementLength(text);

    internal static bool IsEmoji(UIFont font, ReadOnlySpan<char> element) =>
        element[0] >= '\u2300' && EmojiText.Length(font, element) != 0;

    internal static char Base(char first) => char.IsSurrogate(first) ? '?' : first;

    internal static float Advance(UIFont font, ReadOnlySpan<char> element, float scale) =>
        IsEmoji(font, element) ? EmojiText.CodeAdvance(font, scale) : font.AdvanceOf(Base(element[0])) * scale;

    internal static float Measure(UIFont font, ReadOnlySpan<char> text, float scale)
    {
        if (Ascii.IsValid(text))
            return font.Measure(text, scale, markup: false).X;

        float width = 0;
        for (int at = 0; at < text.Length;)
        {
            int length = Length(text[at..]);
            width += Advance(font, text.Slice(at, length), scale);
            char preceding = text[at];
            at += length;
            if (at < text.Length)
                width += font.Kerning(preceding, text[at]) * scale;
        }
        return width;
    }

    internal static char DisplayBase(UIFont font, ReadOnlySpan<char> element, out bool overlay)
    {
        overlay = false;
        if (element.Length > 1)
        {
            char composed = '\0';
            if (element.Length <= 32)
            {
                if (!compositions.GetAlternateLookup<ReadOnlySpan<char>>().TryGetValue(element, out composed))
                    composed = compositions.GetOrAdd(element.ToString(), DisplayNormalization.SingleNfc);
                if (composed != '\0' && font.HasGlyph(composed))
                    return composed;
            }

            overlay = true;
        }
        return Base(element[0]);
    }

    internal static bool IsMark(Rune rune) => Rune.GetUnicodeCategory(rune) is
        UnicodeCategory.NonSpacingMark or UnicodeCategory.SpacingCombiningMark or UnicodeCategory.EnclosingMark;
}
