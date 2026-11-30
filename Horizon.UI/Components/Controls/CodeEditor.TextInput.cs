using System.Numerics;

using Horizon.Platform;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

public partial class CodeEditor
{
    private const int TextContextMargin = 2048;
    private int compositionLength;
    private TextInputRange? compositionReplacement;
    private UITextPosition CompositionStart => compositionReplacement is { } at
        ? document.PositionOf(at.Start) : document.SelectionStart;

    private (UITextDocument Document, int Version, UITextPosition Caret, UITextPosition Anchor, TextInputRange? Replacement,
        string Marked, int Cursor, int Length, UISkin Skin, float Scale, UIRect Area, float Left, float Scroll,
        int First, int Last, TextInputTransform Transform, object? Edit, int Inlays, int Folds) lastTextContext;

    /// <summary>Whether the syntax at a point is prose that can be sent to a system dictionary.</summary>
    public bool IsProseAt(UITextPosition at)
    {
        if (Highlighter is null || CodeLanguages.LanguageIdOf(Highlighter) == "markdown")
            return true;

        at = document.Clamp(at);
        string line = document.LineAt(at.Line);
        var colours = ColoursOf(at.Line, line) ?? FreshColours(at.Line, line);
        if (colours is null)
            return false;
        foreach (var span in colours)
        {
            if (span.Start <= at.Column && at.Column - span.Start < span.Length)
                return span.Kind is SyntaxKind.Comment or SyntaxKind.Text;
        }
        return false;
    }

    private void ClearComposition()
    {
        compositionText = string.Empty;
        compositionCursor = compositionLength = 0;
        compositionReplacement = null;
    }

    private protected override void ApplyTextInput(TextInputEdit edit)
    {
        var expected = edit.Expected;
        if (ReadOnly || ContextSelection() != expected.CommittedSelection ||
            document.TextBetween(document.PositionOf(expected.Start),
                document.PositionOf(expected.Start + expected.Committed.Length)) != expected.Committed)
            return;

        if (!edit.Replacement.IsFound)
        {
            if (edit.Mark is { } mark)
            {
                OnComposition(mark.Text, mark.Selection.Start, mark.Selection.Length);
                compositionReplacement = mark.Replacement;
            }
            else
            {
                ClearComposition();
            }
            return;
        }

        ClearComposition();
        document.Select(document.PositionOf(edit.Replacement.Start), document.PositionOf(edit.Replacement.End));
        document.Insert(edit.Text);
        blink = 0;
        revealCaret = true;
    }

    private TextInputRange ContextSelection()
    {
        UITextPosition from = document.SelectionStart, to = document.SelectionEnd;
        int start = document.OffsetOf(from), end = document.OffsetOf(to);
        if (InsideSurrogatePair(from))
            start--;
        if (InsideSurrogatePair(to))
            end += from == to ? -1 : 1;
        return new TextInputRange(start, end - start);
    }

    private void CaptureTextInput(UISkin skin, float scale, UIRect area, float left, float height, int first, int last)
    {
        if (!TryTextInputTransform(out var transform))
            return;

        var key = (document, document.Version, document.Caret, document.Anchor, compositionReplacement,
            compositionText, compositionCursor, compositionLength, skin, scale, area, left, scrollY, first, last,
            transform, LastTextInputEdit, rowsFor.Inlays, rowsFor.Folds);
        if (TextContext is not null && lastTextContext == key)
            return;

        lastTextContext = key;
        TextInputRange selection = ContextSelection();
        TextInputRange target = compositionReplacement ?? selection;
        int start = document.OffsetOf(document.PositionOf(Math.Max(0, Math.Min(selection.Start, target.Start) - TextContextMargin)));
        int end = document.OffsetOf(document.PositionOf(Math.Max(selection.End, target.End) + TextContextMargin));
        UITextPosition fromPosition = document.PositionOf(start), toPosition = document.PositionOf(end);
        if (InsideSurrogatePair(fromPosition))
        {
            fromPosition = fromPosition with { Column = fromPosition.Column - 1 };
            start--;
        }
        if (InsideSurrogatePair(toPosition))
        {
            toPosition = toPosition with { Column = toPosition.Column + 1 };
            end++;
        }

        string text = document.TextBetween(fromPosition, toPosition);
        TextInputMark? mark = compositionText.Length == 0 ? null : new TextInputMark(
            target, compositionText, new TextInputRange(compositionCursor, compositionLength));
        var state = new TextInputState(start, text, selection, mark);

        var font = FontOf(skin);
        float tab = TabWidth(skin, scale);
        List<TextInputLine> geometry = [];
        int lineNumber = first < rows.Count ? rows[first].Line : 0;
        int lineStart = document.OffsetOf(new UITextPosition(lineNumber, 0));
        for (int i = first; i <= last; i++)
        {
            var row = rows[i];
            while (lineNumber < row.Line)
                lineStart += document.LineAt(lineNumber++).Length + 1;
            if (row.Lens || row.Block || row.Predicted > 0 || lineStart > end)
                continue;

            string line = document.LineAt(row.Line);
            int column = Math.Max(row.Start, start - lineStart);
            int rowEnd = Math.Min(Math.Min(row.End, line.Length), end - lineStart);
            if (column > rowEnd)
                continue;

            var prefix = line.AsSpan(row.Start, column - row.Start);
            float x = left + row.Indent + Width(skin, scale, prefix) + InlaysWidth(skin, scale, row.Line, row.Start, column);
            // The end of a logical line includes its newline, whose leading and trailing edges are the same.
            bool newline = rowEnd == line.Length && lineStart + rowEnd < end && row.Line + 1 < document.LineCount;
            ReadOnlySpan<char> piece = newline ? text.AsSpan(lineStart + column - start, rowEnd - column + 1)
                : line.AsSpan(column, rowEnd - column);
            int atColumn = column, atLine = row.Line;
            geometry.Add(transform.Line(lineStart + column, x, RowTop(area, i, height), height, piece, font, scale, tab,
                n => InlaysWidth(skin, scale, atLine, atColumn + n, atColumn + n + 1)
                    + (n == 0 && HasKerningAcrossStart(atColumn, row.Start, line) ? font.Kerning(line[atColumn - 1], line[atColumn]) * scale : 0)));
        }

        UITextPosition caret = mark.HasValue ? CompositionStart : document.Caret;
        float top = TopOf(area, caret.Line, caret.Column, height);
        float caretX = left + ColumnX(skin, scale, caret.Line, caret.Column);
        TextInputLine? markedLine = null;
        if (mark.HasValue)
        {
            markedLine = transform.Line(target.Start, caretX, top, height, compositionText, font, scale);
            caretX += font.Measure(compositionText.AsSpan(0, compositionCursor), scale, markup: false).X;
        }
        var caretRect = new UIRect(new Vector2(caretX, top - height), new Vector2(caretX + 2, top));
        PublishTextInput(state, transform.Rect(caretRect), [.. geometry], markedLine);

        static bool HasKerningAcrossStart(int column, int rowStart, string line) =>
            column > rowStart && column < line.Length && line[column - 1] != '\t' && line[column] != '\t';
    }

    private bool InsideSurrogatePair(UITextPosition at)
    {
        string line = document.LineAt(at.Line);
        return at.Column > 0 && at.Column < line.Length && char.IsSurrogatePair(line, at.Column - 1);
    }
}
