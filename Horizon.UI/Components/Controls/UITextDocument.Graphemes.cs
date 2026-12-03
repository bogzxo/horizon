using System.Globalization;
using System.Runtime.CompilerServices;
using System.Text;

namespace Horizon.UI.Components;

internal static class TextGraphemes
{
    // Lines are immutable. Compute boundaries only for Unicode lines that need them and let edited lines age out
    // with the editor's undo history.
    private static readonly ConditionalWeakTable<string, int[]> starts = new();

    private static int[] Starts(string line) => starts.GetValue(line, StringInfo.ParseCombiningCharacters);

    internal static int Snap(string line, int column, bool forward = false)
    {
        if (column == 0 || column == line.Length || (line[column - 1] | line[column]) < 128)
            return column;

        int[] boundaries = Starts(line);
        int index = Array.BinarySearch(boundaries, column);
        if (index >= 0)
            return column;
        index = ~index;
        return forward ? index < boundaries.Length ? boundaries[index] : line.Length : boundaries[index - 1];
    }

    internal static int Previous(string line, int column) => column == 0 ? 0 : Snap(line, column - 1);

    internal static int Next(string line, int column) => column == line.Length ? column : Snap(line, column + 1, forward: true);

    internal static int ColumnOf(string line, int utf16Column)
    {
        if (Ascii.IsValid(line.AsSpan(0, utf16Column)))
            return utf16Column;

        int index = Array.BinarySearch(Starts(line), utf16Column);
        return index >= 0 ? index : utf16Column == line.Length ? ~index : ~index - 1;
    }

    internal static int OffsetOfColumn(string line, int column)
    {
        if (Ascii.IsValid(line))
            return Math.Min(line.Length, column);

        int[] boundaries = Starts(line);
        return column < boundaries.Length ? boundaries[column] : line.Length;
    }
}

public sealed partial class UITextDocument
{
    /// <summary>The zero-based displayed column. The original position still uses UTF-16 offsets for integrations.</summary>
    public int GraphemeColumn(UITextPosition position)
    {
        position = SnapCaret(position);
        return TextGraphemes.ColumnOf(lines[position.Line], position.Column);
    }

    internal UITextPosition SnapCaret(UITextPosition position, bool forward = false)
    {
        position = Clamp(position);
        return position with { Column = TextGraphemes.Snap(lines[position.Line], position.Column, forward) };
    }

    private UITextSelection SnapSelection(UITextPosition caret, UITextPosition anchor) =>
        new(SnapCaret(caret, caret > anchor), SnapCaret(anchor, anchor > caret));

    private enum WordPart : byte { Space, Word, Punctuation, Symbol }

    private static WordPart PartAt(string line, int column)
    {
        if (line[column] < 128)
            return char.IsWhiteSpace(line[column]) ? WordPart.Space : IsWordChar(line[column]) ? WordPart.Word : WordPart.Punctuation;
        if (!Rune.TryGetRuneAt(line, column, out Rune rune))
            return WordPart.Symbol;
        if (Rune.IsWhiteSpace(rune))
            return WordPart.Space;
        if (Rune.IsLetterOrDigit(rune) || rune.Value == '_')
            return WordPart.Word;
        return Rune.GetUnicodeCategory(rune) == UnicodeCategory.OtherSymbol ? WordPart.Symbol : WordPart.Punctuation;
    }
}
