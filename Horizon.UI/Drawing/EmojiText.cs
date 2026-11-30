using System.Buffers;
using System.Globalization;
using System.Text;

namespace Horizon.UI.Drawing;

internal static class EmojiText
{
    internal static int Length(UIFont font, ReadOnlySpan<char> text)
    {
        char first = text[0];
        if (first is not (>= '\u2300' and <= '\u27bf' or >= '\ud83c' and <= '\ud83e'))
            return 0;
        if (Rune.DecodeFromUtf16(text, out Rune rune, out _) != OperationStatus.Done)
            return 0;
        if (rune.Value >= 0x1f000)
            return rune.Value <= 0x1faff ? StringInfo.GetNextTextElementLength(text) : 0;

        int length = StringInfo.GetNextTextElementLength(text);
        bool emojiPresentation = length > 1 && text[1] == '\ufe0f';
        return emojiPresentation || (first >= '\u2600' && !font.HasGlyph(first)) ? length : 0;
    }

    internal static float CodeAdvance(UIFont font, float scale) => font.AdvanceOf(' ') * 2.0f * scale;

    internal static float PlainAdvance(UIFont font, ReadOnlySpan<char> text, float scale)
    {
        float width = 0;
        foreach (char unit in text)
            width += font.AdvanceOf(unit) * scale;
        return width;
    }

}
